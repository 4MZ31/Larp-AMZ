//! Update only managed INI values. Preserve comments, order, unknown keys and
//! the existing UTF-8/UTF-16 encoding. Refuse ambiguous legacy encodings.
use std::fs::{self, File};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use larp_game::settings::renamed_key;

#[derive(Default)]
enum Encoding {
    #[default]
    Utf8,
    Bom,
    Utf16(bool),
}

pub(super) struct Ini {
    path: PathBuf,
    encoding: Encoding,
    lines: Vec<String>,
    dirty: bool,
    pub exists: bool,
}

fn entry(line: &str) -> Option<(&str, &str)> {
    let (key, value) = line.split([';', '#']).next()?.split_once('=')?;
    let key = key.trim();
    Some((renamed_key(key).unwrap_or(key), value.trim()))
}

impl Ini {
    pub fn open(path: PathBuf) -> Result<Self> {
        let (bytes, exists) = match fs::read(&path) {
            Ok(data) => (data, true),
            Err(e) if e.kind() == ErrorKind::NotFound => (Vec::new(), false),
            Err(e) => return Err(e).with_context(|| format!("Cannot read {}", path.display())),
        };
        let (text, encoding) =
            if bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff]) {
                ensure!(
                    bytes.len() % 2 == 0,
                    "Incomplete UTF-16 file ({})",
                    path.display()
                );
                let le = bytes[0] == 0xff;
                let units = bytes[2..].chunks_exact(2).map(|p| {
                    if le {
                        u16::from_le_bytes([p[0], p[1]])
                    } else {
                        u16::from_be_bytes([p[0], p[1]])
                    }
                });
                (
                    String::from_utf16(&units.collect::<Vec<_>>())?,
                    Encoding::Utf16(le),
                )
            } else {
                let mut text = String::from_utf8(bytes).with_context(|| {
                    format!("Unknown encoding. File left unchanged ({})", path.display())
                })?;
                let encoding = if text.starts_with('\u{feff}') {
                    text.remove(0);
                    Encoding::Bom
                } else {
                    Encoding::Utf8
                };
                (text, encoding)
            };
        Ok(Self {
            path,
            encoding,
            lines: text.split_inclusive('\n').map(str::to_owned).collect(),
            dirty: false,
            exists,
        })
    }

    pub fn entries(&self) -> impl Iterator<Item = (&str, &str)> {
        self.lines.iter().filter_map(|s| entry(s))
    }

    fn last_key(&self, key: &str) -> Option<usize> {
        // launch.ps1 lowercases options.ini. The engine's F10 parser instead
        // compares keys literally, so an unknown uppercase key must survive.
        let legacy = self.path.ends_with("options.ini");
        self.lines.iter().rposition(|line| {
            entry(line).is_some_and(|(k, _)| k == key || legacy && k.eq_ignore_ascii_case(key))
        })
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        entry(&self.lines[self.last_key(key)?]).map(|(_, v)| v)
    }

    pub fn set(&mut self, section: &str, key: &str, value: &str) {
        let eol = if self.lines.first().is_some_and(|s| s.ends_with("\r\n")) {
            "\r\n"
        } else {
            "\n"
        };
        if let Some(index) = self.last_key(key) {
            let line = &mut self.lines[index];
            let eq = line.find('=').unwrap() + 1;
            let old = line[eq..].split([';', '#', '\r', '\n']).next().unwrap();
            // F10 reads everything after '=' in menu_style.ini, unlike
            // settings.ini. Move inline notes above the managed value.
            let note = if self.path.ends_with("menu_style.ini") {
                line[eq + old.len()..].trim_end_matches(['\r', '\n'])
            } else {
                ""
            };
            if old.trim() == value && note.is_empty() {
                return;
            }
            let start = eq + old.len() - old.trim_start().len();
            if note.is_empty() {
                line.replace_range(start..start + old.trim().len(), value);
            } else {
                let comment = format!("{note}{eol}");
                let end = eq + old.len() + note.len();
                line.replace_range(start..end, value);
                self.lines.insert(index, comment);
            }
        } else {
            let mut pos = self.lines.len();
            if !section.is_empty() {
                let heading = format!("[{section}]");
                if let Some(i) = self.lines.iter().position(|l| l.trim() == heading) {
                    pos = (i + 1..self.lines.len())
                        .find(|&j| self.lines[j].trim().starts_with('['))
                        .unwrap_or(pos);
                } else {
                    self.append(format!("{heading}{eol}"), eol);
                    pos = self.lines.len();
                }
            }
            let row = format!("{key} = {value}{eol}");
            if pos == self.lines.len() {
                self.append(row, eol);
            } else {
                self.lines.insert(pos, row);
            }
        }
        self.dirty = true;
    }

    fn append(&mut self, line: String, eol: &str) {
        if let Some(last) = self.lines.last_mut()
            && !last.ends_with('\n')
        {
            last.push_str(eol);
        }
        self.lines.push(line);
    }

    pub fn save(self) -> Result<()> {
        if !self.dirty {
            return Ok(());
        }
        let text = self.lines.concat();
        let data = match self.encoding {
            Encoding::Utf8 => text.into_bytes(),
            Encoding::Bom => format!("\u{feff}{text}").into_bytes(),
            Encoding::Utf16(le) => std::iter::once(0xfeff)
                .chain(text.encode_utf16())
                .flat_map(if le {
                    u16::to_le_bytes
                } else {
                    u16::to_be_bytes
                })
                .collect(),
        };
        replace(&self.path, &data).with_context(|| format!("Cannot write {}", self.path.display()))
    }
}

fn replace(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension(format!("ini.{}.tmp", std::process::id()));
    let mut file = File::create_new(&tmp)?;
    let result = (|| {
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}
