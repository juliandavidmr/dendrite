use crate::{ReplicaId, SyncBundle, SyncError, check_version};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct EncryptedSyncEnvelope {
    pub format_version: u32,
    pub source_replica: ReplicaId,
    pub nonce: [u8; 12],
    pub ciphertext: Vec<u8>,
    pub tag: [u8; 16],
}

/// The caller must never reuse a nonce with the same key, including across replicas and restarts.
pub fn encrypt_bundle(
    bundle: &SyncBundle,
    key: &[u8; 32],
    nonce: [u8; 12],
) -> Result<EncryptedSyncEnvelope, SyncError> {
    check_version(bundle.format_version)?;
    let mut ciphertext = serde_json::to_vec(&bundle.ops)?;
    if bundle
        .ops
        .iter()
        .any(|op| matches!(op, crate::SyncOp::UpsertPinnedView { .. }))
    {
        // Reject data JSON cannot round-trip (nonfinite floats or excessive nesting).
        let _: Vec<crate::SyncOp> = serde_json::from_slice(&ciphertext)?;
    }
    apply_keystream(&mut ciphertext, key, &nonce)?;
    let tag = authenticate(
        &aad(bundle.format_version, bundle.source_replica),
        &ciphertext,
        key,
        &nonce,
    );
    Ok(EncryptedSyncEnvelope {
        format_version: bundle.format_version,
        source_replica: bundle.source_replica,
        nonce,
        ciphertext,
        tag,
    })
}

/// Authenticate the entire envelope before decrypting or parsing its operations.
pub fn decrypt_bundle(
    envelope: &EncryptedSyncEnvelope,
    key: &[u8; 32],
) -> Result<SyncBundle, SyncError> {
    check_length(envelope.ciphertext.len())?;
    let expected = authenticate(
        &aad(envelope.format_version, envelope.source_replica),
        &envelope.ciphertext,
        key,
        &envelope.nonce,
    );
    let mut diff = 0;
    for (left, right) in expected.into_iter().zip(envelope.tag) {
        // Do not short-circuit or lower this to an early-exit comparison.
        diff |= std::hint::black_box(left ^ right);
    }
    if diff != 0 {
        return Err(SyncError::AuthenticationFailed);
    }
    check_version(envelope.format_version)?;
    let mut plaintext = envelope.ciphertext.clone();
    apply_keystream(&mut plaintext, key, &envelope.nonce)?;
    Ok(SyncBundle {
        format_version: envelope.format_version,
        source_replica: envelope.source_replica,
        ops: serde_json::from_slice(&plaintext)?,
    })
}

fn aad(version: u32, replica: ReplicaId) -> [u8; 20] {
    let mut bytes = [0; 20];
    bytes[..4].copy_from_slice(&version.to_le_bytes());
    bytes[4..].copy_from_slice(replica.0.as_bytes());
    bytes
}

fn read_u32(bytes: &[u8]) -> u32 {
    u32::from_le_bytes(bytes[..4].try_into().expect("four-byte word"))
}

fn quarter_round(state: &mut [u32; 16], [a, b, c, d]: [usize; 4]) {
    state[a] = state[a].wrapping_add(state[b]);
    state[d] = (state[d] ^ state[a]).rotate_left(16);
    state[c] = state[c].wrapping_add(state[d]);
    state[b] = (state[b] ^ state[c]).rotate_left(12);
    state[a] = state[a].wrapping_add(state[b]);
    state[d] = (state[d] ^ state[a]).rotate_left(8);
    state[c] = state[c].wrapping_add(state[d]);
    state[b] = (state[b] ^ state[c]).rotate_left(7);
}

fn chacha20_block(key: &[u8; 32], nonce: &[u8; 12], counter: u32) -> [u8; 64] {
    let mut initial = [0; 16];
    for (word, bytes) in initial[..12].iter_mut().zip(
        b"expand 32-byte k"
            .chunks_exact(4)
            .chain(key.chunks_exact(4)),
    ) {
        *word = read_u32(bytes);
    }
    initial[12] = counter;
    for (word, bytes) in initial[13..].iter_mut().zip(nonce.chunks_exact(4)) {
        *word = read_u32(bytes);
    }
    let mut state = initial;
    for _ in 0..10 {
        for indices in [
            [0, 4, 8, 12],
            [1, 5, 9, 13],
            [2, 6, 10, 14],
            [3, 7, 11, 15],
            [0, 5, 10, 15],
            [1, 6, 11, 12],
            [2, 7, 8, 13],
            [3, 4, 9, 14],
        ] {
            quarter_round(&mut state, indices);
        }
    }
    let mut block = [0; 64];
    for ((word, base), bytes) in state
        .into_iter()
        .zip(initial)
        .zip(block.chunks_exact_mut(4))
    {
        bytes.copy_from_slice(&word.wrapping_add(base).to_le_bytes());
    }
    block
}

fn check_length(len: usize) -> Result<(), SyncError> {
    if len as u64 > u64::from(u32::MAX) * 64 {
        Err(SyncError::MessageTooLarge)
    } else {
        Ok(())
    }
}

fn apply_keystream(data: &mut [u8], key: &[u8; 32], nonce: &[u8; 12]) -> Result<(), SyncError> {
    check_length(data.len())?;
    for (chunk, counter) in data.chunks_mut(64).zip(1..=u32::MAX) {
        for (byte, stream) in chunk.iter_mut().zip(chacha20_block(key, nonce, counter)) {
            *byte ^= stream;
        }
    }
    Ok(())
}

const LIMB_BITS: usize = 26;
const MASK: u64 = (1 << LIMB_BITS) - 1;

fn limbs(bytes: &[u8; 16]) -> [u64; 5] {
    let value = u128::from_le_bytes(*bytes);
    std::array::from_fn(|i| ((value >> (i * LIMB_BITS)) as u64) & MASK)
}

// RFC 8439 §2.8: block 0 is the Poly1305 key; the MAC input is padded to whole blocks.
fn authenticate(aad: &[u8], data: &[u8], key: &[u8; 32], nonce: &[u8; 12]) -> [u8; 16] {
    let block = chacha20_block(key, nonce, 0);
    let clamped = u128::from_le_bytes(block[..16].try_into().unwrap())
        & 0x0fff_fffc_0fff_fffc_0fff_fffc_0fff_ffff;
    let r = limbs(&clamped.to_le_bytes());
    let pad = u128::from_le_bytes(block[16..32].try_into().unwrap());
    let mut h = [0; 5];

    let mut lengths = [0; 16];
    lengths[..8].copy_from_slice(&(aad.len() as u64).to_le_bytes());
    lengths[8..].copy_from_slice(&(data.len() as u64).to_le_bytes());
    for chunk in aad
        .chunks(16)
        .chain(data.chunks(16))
        .chain([lengths.as_slice()])
    {
        let mut padded = [0; 16];
        padded[..chunk.len()].copy_from_slice(chunk);
        let mut n = limbs(&padded);
        n[4] |= 1 << 24; // The Poly1305 1 bit is at bit 128 for a full block.
        for i in 0..5 {
            h[i] += n[i];
        }

        // In radix 2^26, the fifth power reduces to 5 modulo 2^130 - 5.
        let mut product = [0; 5];
        for (i, left) in h.into_iter().enumerate() {
            for (j, right) in r.into_iter().enumerate() {
                if i + j < 5 {
                    product[i + j] += left * right;
                } else {
                    product[i + j - 5] += 5 * left * right;
                }
            }
        }
        for i in 0..4 {
            product[i + 1] += product[i] >> LIMB_BITS;
            h[i] = product[i] & MASK;
        }
        h[4] = product[4] & MASK;
        h[0] += 5 * (product[4] >> LIMB_BITS);
        h[1] += h[0] >> LIMB_BITS;
        h[0] &= MASK;
    }

    // Try h + 5; a carry out of bit 129 means it represents h - (2^130 - 5).
    // Select the reduced value with a mask, without branching on the tag or key.
    let mut carry = 5;
    let mut reduced = [0; 5];
    for (digit, out) in h.into_iter().zip(&mut reduced) {
        let sum = digit + carry;
        *out = sum & MASK;
        carry = sum >> LIMB_BITS;
    }
    let select = 0u64.wrapping_sub(carry);
    let mut low = 0u128;
    for (i, (original, reduced)) in h.into_iter().zip(reduced).enumerate() {
        let digit = (original & !select) | (reduced & select);
        low = low.wrapping_add(u128::from(digit) << (i * LIMB_BITS));
    }
    low.wrapping_add(pad).to_le_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    fn hex(value: &str) -> Vec<u8> {
        value
            .split_whitespace()
            .flat_map(|s| {
                s.as_bytes().chunks_exact(2).map(|bytes| {
                    u8::from_str_radix(std::str::from_utf8(bytes).unwrap(), 16).unwrap()
                })
            })
            .collect()
    }

    #[test]
    fn rfc8439_section_2_8_2() {
        let key = hex("808182838485868788898a8b8c8d8e8f 909192939495969798999a9b9c9d9e9f")
            .try_into()
            .unwrap();
        let nonce = hex("070000004041424344454647").try_into().unwrap();
        let aad = hex("50515253c0c1c2c3c4c5c6c7");
        let mut ciphertext = hex(
            "4c616469657320616e642047656e746c 656d656e206f662074686520636c6173
             73206f66202739393a20496620492063 6f756c64206f6666657220796f75206f
             6e6c79206f6e652074697020666f7220 746865206675747572652c2073756e73
             637265656e20776f756c642062652069 742e",
        );
        apply_keystream(&mut ciphertext, &key, &nonce).unwrap();
        assert_eq!(
            ciphertext,
            hex(
                "d31a8d34648e60db7b86afbc53ef7ec2 a4aded51296e08fea9e2b5a736ee62d6
             3dbea45e8ca9671282fafb69da92728b 1a71de0a9e060b2905d6a5b67ecd3b36
             92ddbd7f2d778b8c9803aee328091b58 fab324e4fad675945585808b4831d7bc
             3ff4def08e4b7a9de576d26586cec64b 6116",
            )
        );
        assert_eq!(
            authenticate(&aad, &ciphertext, &key, &nonce).as_slice(),
            hex("1ae10b594f09e26a7e902ecbd0600691")
        );
    }

    #[test]
    fn envelopes_roundtrip_and_reject_tampering() {
        use crate::{HlcTimestamp, SYNC_FORMAT_VERSION, SyncOp};
        use notes_domain::NoteId;
        let source_replica = ReplicaId(Uuid::from_u128(14));
        let bundle = SyncBundle {
            format_version: SYNC_FORMAT_VERSION,
            source_replica,
            ops: vec![SyncOp::DeleteNote {
                note_id: NoteId::from_u128(10),
                ts: HlcTimestamp {
                    physical_ms: 15,
                    logical: 0,
                    replica: source_replica,
                },
            }],
        };
        let key = [42; 32];
        let envelope = encrypt_bundle(&bundle, &key, [7; 12]).unwrap();
        let json = serde_json::to_vec(&envelope).unwrap();
        assert_eq!(
            decrypt_bundle(&serde_json::from_slice(&json).unwrap(), &key).unwrap(),
            bundle
        );
        for field in 0..5 {
            let mut corrupt = envelope.clone();
            match field {
                0 => corrupt.ciphertext[0] ^= 1,
                1 => corrupt.tag[15] ^= 1,
                2 => corrupt.format_version ^= 1,
                3 => corrupt.source_replica = ReplicaId(Uuid::nil()),
                _ => corrupt.nonce[11] ^= 1,
            }
            assert_eq!(
                decrypt_bundle(&corrupt, &key),
                Err(SyncError::AuthenticationFailed)
            );
        }
        assert_eq!(
            decrypt_bundle(&envelope, &[43; 32]),
            Err(SyncError::AuthenticationFailed)
        );
    }
}
