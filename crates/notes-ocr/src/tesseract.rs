//! Tesseract command-line engine: works wherever `tesseract` is installed (Windows, Linux,
//! macOS). Reads the image from stdin and parses the TSV output, which has per-word boxes.

use std::{
    collections::BTreeMap,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use crate::{ImageText, OcrEngine, OcrError, TextRegion, is_svg};

/// Languages used when their trained data is installed (Spanish and English first).
const PREFERRED_LANGS: &[&str] = &["spa", "eng"];

pub struct TesseractEngine {
    bin: PathBuf,
    /// `-l` argument, e.g. `spa+eng`; `None` uses Tesseract's default.
    langs: Option<String>,
}

impl TesseractEngine {
    /// Finds `tesseract` on `PATH` or in the usual install folders (desktop apps often start
    /// with a minimal `PATH`), and the languages it has data for.
    pub fn detect() -> Option<Self> {
        let bin = find_binary()?;
        let langs = command(&bin)
            .arg("--list-langs")
            .output()
            .ok()
            .filter(|out| out.status.success())
            .map(|out| {
                // The language list goes to stdout on recent versions, stderr on old ones.
                let listed = format!(
                    "{}\n{}",
                    String::from_utf8_lossy(&out.stdout),
                    String::from_utf8_lossy(&out.stderr)
                );
                let available: Vec<&str> = listed.lines().map(str::trim).collect();
                PREFERRED_LANGS
                    .iter()
                    .filter(|lang| available.contains(lang))
                    .copied()
                    .collect::<Vec<_>>()
                    .join("+")
            })
            .filter(|langs| !langs.is_empty());
        Some(Self { bin, langs })
    }
}

impl OcrEngine for TesseractEngine {
    fn id(&self) -> &'static str {
        "tesseract"
    }

    fn recognize(&self, image: &[u8]) -> Result<ImageText, OcrError> {
        if is_svg(image) {
            return Err(OcrError::UnsupportedImage);
        }
        let mut cmd = command(&self.bin);
        cmd.args(["stdin", "stdout"]);
        if let Some(langs) = &self.langs {
            cmd.args(["-l", langs]);
        }
        let mut child = cmd
            .arg("tsv")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| OcrError::Failed(e.to_string()))?;
        let mut stdin = child.stdin.take().expect("piped stdin");
        let bytes = image.to_vec();
        // Write from another thread so a full stdout pipe cannot deadlock the write.
        let writer = std::thread::spawn(move || stdin.write_all(&bytes));
        let output = child
            .wait_with_output()
            .map_err(|e| OcrError::Failed(e.to_string()))?;
        let _ = writer.join();
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(OcrError::Failed(stderr.trim().chars().take(300).collect()));
        }
        Ok(ImageText::new(
            self.id(),
            parse_tsv(&String::from_utf8_lossy(&output.stdout)),
        ))
    }
}

fn command(bin: &Path) -> Command {
    #[allow(unused_mut)]
    let mut cmd = Command::new(bin);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW: no console flashing up from a GUI app.
        cmd.creation_flags(0x0800_0000);
    }
    cmd
}

fn find_binary() -> Option<PathBuf> {
    let exe = if cfg!(windows) {
        "tesseract.exe"
    } else {
        "tesseract"
    };
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|path| std::env::split_paths(&path).collect())
        .unwrap_or_default();
    if cfg!(windows) {
        for var in ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"] {
            if let Some(base) = std::env::var_os(var) {
                dirs.push(PathBuf::from(&base).join("Tesseract-OCR"));
                dirs.push(PathBuf::from(base).join("Programs").join("Tesseract-OCR"));
            }
        }
    } else {
        dirs.extend(
            [
                "/opt/homebrew/bin",
                "/usr/local/bin",
                "/usr/bin",
                "/snap/bin",
            ]
            .map(PathBuf::from),
        );
    }
    dirs.into_iter()
        .map(|dir| dir.join(exe))
        .find(|candidate| candidate.is_file())
}

/// Turns Tesseract's TSV (one row per page/block/paragraph/line/word) into line regions:
/// words are joined per line, boxes merged and normalized by the page size.
pub fn parse_tsv(tsv: &str) -> Vec<TextRegion> {
    struct Line {
        words: Vec<String>,
        conf_sum: f32,
        left: f32,
        top: f32,
        right: f32,
        bottom: f32,
    }
    let mut page = (0.0f32, 0.0f32);
    let mut lines: BTreeMap<(u32, u32, u32, u32), Line> = BTreeMap::new();
    for row in tsv.lines().skip(1) {
        let cols: Vec<&str> = row.split('\t').collect();
        if cols.len() < 12 {
            continue;
        }
        let num = |i: usize| cols[i].trim().parse::<f32>().unwrap_or(-1.0);
        let id = |i: usize| cols[i].trim().parse::<u32>().unwrap_or(0);
        match cols[0].trim() {
            "1" => page = (num(8), num(9)),
            "5" => {
                let text = cols[11..].join("\t");
                let text = text.trim();
                let conf = num(10);
                if text.is_empty() || conf < 0.0 {
                    continue;
                }
                let (left, top) = (num(6), num(7));
                let (right, bottom) = (left + num(8), top + num(9));
                let line = lines.entry((id(1), id(2), id(3), id(4))).or_insert(Line {
                    words: Vec::new(),
                    conf_sum: 0.0,
                    left,
                    top,
                    right,
                    bottom,
                });
                line.words.push(text.to_owned());
                line.conf_sum += conf;
                line.left = line.left.min(left);
                line.top = line.top.min(top);
                line.right = line.right.max(right);
                line.bottom = line.bottom.max(bottom);
            }
            _ => {}
        }
    }
    let (width, height) = page;
    if width <= 0.0 || height <= 0.0 {
        return Vec::new();
    }
    lines
        .into_values()
        .map(|line| TextRegion {
            confidence: line.conf_sum / line.words.len() as f32 / 100.0,
            text: line.words.join(" "),
            bbox: [
                line.left / width,
                line.top / height,
                (line.right - line.left) / width,
                (line.bottom - line.top) / height,
            ],
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joins_words_per_line_and_normalizes_boxes() {
        let tsv = "level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext\n\
            1\t1\t0\t0\t0\t0\t0\t0\t1000\t500\t-1\t\n\
            2\t1\t1\t0\t0\t0\t100\t50\t300\t40\t-1\t\n\
            5\t1\t1\t1\t1\t1\t100\t50\t120\t40\t96.5\tVena\n\
            5\t1\t1\t1\t1\t2\t230\t52\t170\t38\t91.5\tporta\n\
            5\t1\t2\t1\t1\t1\t600\t400\t100\t20\t80\tHígado\n\
            5\t1\t2\t1\t1\t2\t700\t400\t10\t20\t-1\t\n";
        let regions = parse_tsv(tsv);
        assert_eq!(regions.len(), 2);
        assert_eq!(regions[0].text, "Vena porta");
        assert_eq!(regions[0].bbox, [0.1, 0.1, 0.3, 0.08]);
        assert!((regions[0].confidence - 0.94).abs() < 1e-4);
        assert_eq!(regions[1].text, "Hígado");
    }

    #[test]
    fn output_without_a_page_row_yields_nothing() {
        assert!(parse_tsv("level\n5\t1\t1\t1\t1\t1\t0\t0\t1\t1\t90\tx\n").is_empty());
    }
}
