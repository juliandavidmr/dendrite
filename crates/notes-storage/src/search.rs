use notes_domain::NoteId;
use rusqlite::{Connection, params};

use crate::{StoreError, note_id};

#[derive(Clone, Debug, PartialEq)]
pub struct NoteSearchHit {
    pub id: NoteId,
    pub title: String,
    pub snippet: String,
    /// BM25 score; lower means a better match.
    pub score: f64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NoteCandidate {
    pub id: NoteId,
    pub title: String,
}

pub(crate) fn search(
    connection: &Connection,
    input: &str,
    limit: usize,
) -> Result<Vec<NoteSearchHit>, StoreError> {
    let query = literal_query(input, false);
    if query.is_empty() || limit == 0 {
        return Ok(Vec::new());
    }
    let mut statement = connection.prepare_cached(
        "SELECT n.id, n.title, snippet(notes_fts, -1, '[', ']', '…', 18), rank
         FROM notes_fts JOIN notes n ON n.fts_id = notes_fts.rowid
         WHERE notes_fts MATCH ?1 AND rank MATCH 'bm25(5.0, 1.0)'
         ORDER BY rank, n.fts_id LIMIT ?2",
    )?;
    Ok(statement
        .query_map(params![query, sql_limit(limit)], |row| {
            Ok(NoteSearchHit {
                id: note_id(row, 0)?,
                title: row.get(1)?,
                snippet: row.get(2)?,
                score: row.get(3)?,
            })
        })?
        .collect::<Result<_, _>>()?)
}

pub(crate) fn candidates(
    connection: &Connection,
    input: &str,
    limit: usize,
) -> Result<Vec<NoteCandidate>, StoreError> {
    let input = input.trim().trim_start_matches('@').trim_start();
    let query = literal_query(input, true);
    let limit = sql_limit(limit);
    let (sql, args): (_, &[&dyn rusqlite::ToSql]) = if input.is_empty() {
        (
            "SELECT id, title FROM notes WHERE deleted = 0
             ORDER BY modified_at_ms DESC, revision DESC, fts_id DESC LIMIT ?1",
            &[&limit],
        )
    } else if query.is_empty() {
        return Ok(Vec::new());
    } else {
        (
            "SELECT n.id, n.title FROM notes_fts JOIN notes n ON n.fts_id = notes_fts.rowid
             WHERE notes_fts MATCH ?2 AND rank MATCH 'bm25(5.0, 1.0)'
             ORDER BY instr(lower(n.title), lower(?3)) = 1 DESC, rank, n.fts_id LIMIT ?1",
            &[&limit, &query, &input],
        )
    };
    let mut statement = connection.prepare_cached(sql)?;
    Ok(statement
        .query_map(args, |row| {
            Ok(NoteCandidate {
                id: note_id(row, 0)?,
                title: row.get(1)?,
            })
        })?
        .collect::<Result<_, _>>()?)
}

fn sql_limit(limit: usize) -> i64 {
    i64::try_from(limit).unwrap_or(i64::MAX)
}

fn literal_query(input: &str, candidates: bool) -> String {
    let mut parts = Vec::new();
    let mut rest = input.trim();
    // Bounded literal clauses keep user input out of the FTS expression grammar.
    while !rest.is_empty() && parts.len() < 32 {
        let (text, tail) = match rest.strip_prefix('"').and_then(|s| s.split_once('"')) {
            Some(phrase) => phrase,
            None => rest.split_at(rest.find(char::is_whitespace).unwrap_or(rest.len())),
        };
        let prefix = text.ends_with('*') || tail.starts_with('*');
        rest = tail.strip_prefix('*').unwrap_or(tail).trim_start();
        let text = text
            .trim_end_matches('*')
            .replace('\0', " ")
            .replace('"', "\"\"");
        if text.chars().any(char::is_alphanumeric) {
            let star = if prefix || (candidates && rest.is_empty()) {
                "*"
            } else {
                ""
            };
            parts.push(format!("\"{text}\"{star}"));
        }
    }
    parts.join(if candidates { " OR " } else { " AND " })
}
