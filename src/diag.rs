// Copy diagnostics: the plain text the user pastes into a support mail. The app's and Windows' versions, the WebView2
// runtime's and the log's tail, each line scrubbed of paths, emails, key-shaped values and the user's name (N3, N38).
// It reads a file: build it on a worker, never the UI thread (N1).
use std::io::{Read, Seek, SeekFrom};

use windows::{
    core::{w, PCWSTR},
    Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, REG_ROUTINE_FLAGS, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RRF_SUBKEY_WOW6464KEY},
};

use crate::{brand, paths, pure};

const LOG_LINES: usize = 200;
const LOG_BYTES: u64 = 32 * 1024;

pub fn report() -> String {
    let test = if paths::is_install() { "" } else { " (test build)" };
    let webview = wry::webview_version().unwrap_or_else(|_| "unknown".into());
    let user = std::env::var("USERNAME").unwrap_or_default();
    let log = std::fs::File::open(paths::log_file()).map(|f| tail(f, LOG_BYTES, LOG_LINES)).unwrap_or_default();
    let mut out =
        format!("{} {}{test}\n{}\nWebView2 {}\n\nLog (last {LOG_LINES} lines):\n", brand::NAME, env!("CARGO_PKG_VERSION"), windows_version(), webview);
    for line in log.lines() {
        out.push_str(&scrub(line, &user));
        out.push('\n');
    }
    out
}

// "Windows 11 25H2, build 26100.4652". ProductName still says Windows 10 on 11, so the name comes from the build
fn windows_version() -> String {
    let build = reg(w!("CurrentBuild"), RRF_RT_REG_SZ).map(|b| String::from_utf16_lossy(&b).trim_end_matches('\0').to_string()).unwrap_or_default();
    let display = reg(w!("DisplayVersion"), RRF_RT_REG_SZ).map(|b| String::from_utf16_lossy(&b).trim_end_matches('\0').to_string()).unwrap_or_default();
    let ubr = reg(w!("UBR"), RRF_RT_REG_DWORD).map(|b| u32::from(b[0]) | u32::from(b[1]) << 16);
    let name = if build.parse::<u32>().is_ok_and(|b| b >= 22000) { "Windows 11" } else { "Windows 10" };
    let build = if build.is_empty() { "unknown".into() } else { ubr.map_or(build.clone(), |u| format!("{build}.{u}")) };
    format!("{name}{}{display}, build {build}", if display.is_empty() { "" } else { " " })
}

// A value of HKLM's CurrentVersion from the 64-bit view, as UTF-16 units (a DWORD is two)
fn reg(name: PCWSTR, flags: REG_ROUTINE_FLAGS) -> Option<Vec<u16>> {
    let mut buf = [0u16; 64];
    let mut size = (buf.len() * 2) as u32;
    let key = w!(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion");
    let r = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, key, name, flags | RRF_SUBKEY_WOW6464KEY, None, Some(buf.as_mut_ptr() as _), Some(&mut size)) };
    if r.is_err() {
        return None;
    }
    Some(buf[..(size as usize / 2).clamp(2, buf.len())].to_vec())
}

// The last `lines` lines within the last `bytes` bytes: the log can near 1 MB, so it seeks rather than reads it whole
fn tail(mut f: impl Read + Seek, bytes: u64, lines: usize) -> String {
    let Ok(len) = f.seek(SeekFrom::End(0)) else { return String::new() };
    let from = len.saturating_sub(bytes);
    let mut buf = Vec::new();
    if f.seek(SeekFrom::Start(from)).is_err() || f.read_to_end(&mut buf).is_err() {
        return String::new();
    }
    let text = String::from_utf8_lossy(&buf);
    // Mid-file, the first line is cut
    let text = if from > 0 { text.split_once('\n').map_or("", |(_, rest)| rest) } else { &text };
    let all: Vec<&str> = text.lines().collect();
    all[all.len().saturating_sub(lines)..].join("\n")
}

// The line with each Windows path, email, key-shaped value and the user's name replaced by a placeholder. Keys go
// before the name: a name inside a key would split it into pieces key_shapes no longer sees
fn scrub(line: &str, user: &str) -> String {
    let line = replace(line, &path_spans(line), "<path>");
    let line = replace(&line, &email_spans(&line), "<email>");
    let line = replace(&line, &pure::key_shapes(&line), "<key>");
    replace(&line, &word_spans(&line, user), "<user>")
}

fn replace(text: &str, spans: &[(usize, usize)], with: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut pos = 0;
    for &(start, end) in spans {
        out.push_str(&text[pos..start]);
        out.push_str(with);
        pos = end;
    }
    out.push_str(&text[pos..]);
    out
}

// X:\…, X:/…, \\server\… and %VAR%… paths. A path runs to a quote, a colon, a comma or the like; past a space only
// when the next word has a slash in it too (C:\Program Files\…), so the message after a path stays
fn path_spans(text: &str) -> Vec<(usize, usize)> {
    let b = text.as_bytes();
    let slash = |c: u8| c == b'\\' || c == b'/';
    let stop = |c: u8| matches!(c, b'"' | b'\'' | b'<' | b'>' | b'|' | b'*' | b'?' | b':' | b',' | b';' | b'\t' | b'\r' | b'\n');
    let at = |i: usize| b.get(i).copied().unwrap_or(0);
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let drive = at(i).is_ascii_alphabetic() && at(i + 1) == b':' && slash(at(i + 2)) && (i == 0 || !b[i - 1].is_ascii_alphanumeric());
        let unc = at(i) == b'\\' && at(i + 1) == b'\\';
        let var = (at(i) == b'%' && (at(i + 1).is_ascii_alphabetic() || at(i + 1) == b'_'))
            .then(|| b[i + 1..].iter().position(|&c| !(c.is_ascii_alphanumeric() || matches!(c, b'_' | b'(' | b')'))))
            .flatten()
            .filter(|&n| at(i + 1 + n) == b'%')
            .map(|n| i + n + 2);
        let Some(mut j) = (if drive {
            Some(i + 3)
        } else if unc {
            Some(i + 2)
        } else {
            var
        }) else {
            i += 1;
            continue;
        };
        while j < b.len() && !stop(b[j]) {
            if b[j] == b' ' {
                let word = b[j + 1..].iter().position(|&c| c == b' ' || stop(c)).map_or(b.len(), |n| j + 1 + n);
                if !b[j + 1..word].iter().any(|&c| slash(c)) {
                    break;
                }
                j = word;
                continue;
            }
            j += 1;
        }
        out.push((i, j));
        i = j;
    }
    out
}

// name@domain.tld
fn email_spans(text: &str) -> Vec<(usize, usize)> {
    let b = text.as_bytes();
    let local = |c: u8| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'%' | b'+' | b'-');
    let domain = |c: u8| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-');
    let mut out: Vec<(usize, usize)> = Vec::new();
    for at in b.iter().enumerate().filter(|(_, &c)| c == b'@').map(|(i, _)| i) {
        let floor = out.last().map_or(0, |s| s.1);
        if at < floor {
            continue;
        }
        let start = at - b[floor..at].iter().rev().take_while(|&&c| local(c)).count();
        let mut end = at + 1 + b[at + 1..].iter().take_while(|&&c| domain(c)).count();
        while end > at + 1 && b[end - 1] == b'.' {
            end -= 1;
        }
        let host = &text[at + 1..end];
        if start < at && host.split('.').count() >= 2 && host.split('.').all(|l| !l.is_empty()) {
            out.push((start, end));
        }
    }
    out
}

// Each whole-word `word`, ASCII case ignored; none for a name under two characters (it would hit everything)
fn word_spans(text: &str, word: &str) -> Vec<(usize, usize)> {
    let n = word.len();
    if word.chars().count() < 2 {
        return Vec::new();
    }
    let edge = |c: Option<char>| !c.is_some_and(char::is_alphanumeric);
    let mut out = Vec::new();
    let mut i = 0;
    while i + n <= text.len() {
        let hit = text.is_char_boundary(i) && text.as_bytes()[i..i + n].eq_ignore_ascii_case(word.as_bytes());
        if hit && edge(text[..i].chars().next_back()) && edge(text[i + n..].chars().next()) {
            out.push((i, i + n));
            i += n;
        } else {
            i += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrub_replaces_paths() {
        assert_eq!(scrub(r"open C:\Users\Kim\AppData\x.txt failed", "kim"), "open <path> failed");
        assert_eq!(scrub(r#"load "C:\Program Files\Rondell\a b\x.dll": denied"#, ""), r#"load "<path>": denied"#);
        assert_eq!(scrub("saved to d:/notes/today.md", ""), "saved to <path>");
        assert_eq!(scrub(r"share \\server\team\plans.docx gone", ""), "share <path> gone");
        assert_eq!(scrub(r"in %LOCALAPPDATA%\Rondell, then %TEMP%", ""), "in <path>, then <path>");
        assert_eq!(scrub("fetch https://example.com/a and 100% done", ""), "fetch https://example.com/a and 100% done");
    }

    #[test]
    fn scrub_replaces_keys_emails_and_the_user() {
        assert_eq!(scrub("sent sk-abcdefghijklmnopqrstuvwx1234 back", ""), "sent <key> back");
        assert_eq!(scrub("from kim.lee+x@mail.example.org.", ""), "from <email>.");
        assert_eq!(scrub("signed in as Kimberly (kimberly)", "kimberly"), "signed in as <user> (<user>)");
        assert_eq!(scrub("Kimberlyn kept", "kimberly"), "Kimberlyn kept");
    }

    #[test]
    fn scrub_leaves_a_normal_line() {
        let line = "12:04:31 ring opened in 14 ms, pill Translate ran (3 steps) @ 60 fps";
        assert_eq!(scrub(line, "kim"), line);
    }

    #[test]
    fn tail_keeps_the_last_whole_lines() {
        let text: String = (0..1000).map(|i| format!("line {i}\n")).collect();
        let t = tail(std::io::Cursor::new(text.as_bytes()), 100, 5);
        assert_eq!(t, "line 995\nline 996\nline 997\nline 998\nline 999");
        let t = tail(std::io::Cursor::new(text.as_bytes()), 30, 200);
        assert!(t.starts_with("line ") && t.ends_with("line 999") && t.lines().count() == 3);
        assert_eq!(tail(std::io::Cursor::new(b"a\nb\n"), 100, 200), "a\nb");
    }

    #[test]
    fn report_has_the_version_and_no_path() {
        crate::log(&format!("diag test {}", env!("CARGO_MANIFEST_DIR")));
        let r = report();
        assert!(r.starts_with(&format!("{} {} (test build)\nWindows 1", brand::NAME, env!("CARGO_PKG_VERSION"))), "{r}");
        assert!(r.contains("diag test <path>") && !r.contains(env!("CARGO_MANIFEST_DIR")), "{r}");
        assert!(path_spans(&r).is_empty(), "{r}");
    }
}
