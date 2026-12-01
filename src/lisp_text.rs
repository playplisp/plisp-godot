//! Pure text work for the editor, with no Godot types, so it is unit tested: syntax colouring with rainbow
//! brackets, and parinfer's indent mode (closing brackets follow indentation).

/// What a run of characters is, for colouring.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Plain,
    Comment,
    Str,
    Number,
    Keyword,
    Special,
    Bracket(u8),
}

/// The scanner state at the start of a line.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LineStart {
    pub depth: u32,
    pub in_string: bool,
}

const SPECIAL: &[&str] = &[
    "def", "defn", "defn-", "defmacro", "defonce", "fn", "let", "if", "if-let", "when", "when-let", "when-not",
    "cond", "condp", "case", "do", "loop", "recur", "ns", "quote", "var", "try", "catch", "finally", "throw",
    "and", "or", "not", "doseq", "dotimes", "for", "letfn", "->", "->>", "some->", "cond->", "as->", "require",
    "defrecord", "defprotocol", "deftype", "defmulti", "defmethod", "if-not", "binding",
];

fn opener(c: char) -> Option<char> {
    match c {
        '(' => Some(')'),
        '[' => Some(']'),
        '{' => Some('}'),
        _ => None,
    }
}

fn is_closer(c: char) -> bool {
    matches!(c, ')' | ']' | '}')
}

fn is_delim(c: char) -> bool {
    c.is_whitespace() || matches!(c, '(' | ')' | '[' | ']' | '{' | '}' | '"' | ';' | ',')
}

/// The state at the start of every line, plus one more for the end of the text.
pub fn line_starts(lines: &[&str]) -> Vec<LineStart> {
    let mut out = Vec::with_capacity(lines.len() + 1);
    let mut st = LineStart::default();
    for line in lines {
        out.push(st);
        st = scan_line(line, st, &mut |_, _, _| {});
    }
    out.push(st);
    out
}

/// Scan one line from `st`, calling `emit(column, len, kind)` for each coloured run. Returns the state after.
pub fn scan_line(line: &str, mut st: LineStart, emit: &mut dyn FnMut(usize, usize, Kind)) -> LineStart {
    let chars: Vec<char> = line.chars().collect();
    let mut i = 0;
    if st.in_string {
        let end = string_end(&chars, 0);
        emit(0, end.unwrap_or(chars.len()), Kind::Str);
        match end {
            Some(e) => {
                st.in_string = false;
                i = e;
            }
            None => return st,
        }
    }
    while i < chars.len() {
        let c = chars[i];
        if c == ';' {
            emit(i, chars.len() - i, Kind::Comment);
            break;
        }
        if c == '\\' {
            // A character literal: \a, \newline, \(
            let start = i;
            i += 1;
            if i < chars.len() {
                i += 1;
                while i < chars.len() && !is_delim(chars[i]) {
                    i += 1;
                }
            }
            emit(start, i - start, Kind::Str);
            continue;
        }
        if c == '"' {
            match string_end(&chars, i + 1) {
                Some(e) => {
                    emit(i, e - i, Kind::Str);
                    i = e;
                }
                None => {
                    emit(i, chars.len() - i, Kind::Str);
                    st.in_string = true;
                    return st;
                }
            }
            continue;
        }
        if opener(c).is_some() {
            emit(i, 1, Kind::Bracket((st.depth % 6) as u8));
            st.depth += 1;
            i += 1;
            continue;
        }
        if is_closer(c) {
            st.depth = st.depth.saturating_sub(1);
            emit(i, 1, Kind::Bracket((st.depth % 6) as u8));
            i += 1;
            continue;
        }
        if is_delim(c) {
            i += 1;
            continue;
        }
        let start = i;
        while i < chars.len() && !is_delim(chars[i]) {
            i += 1;
        }
        let word: String = chars[start..i].iter().collect();
        let after_open = start > 0 && chars[start - 1] == '(';
        let kind = if word.starts_with(':') {
            Kind::Keyword
        } else if word.chars().next().is_some_and(|d| d.is_ascii_digit())
            || (word.len() > 1 && (word.starts_with('-') || word.starts_with('+')) && word[1..].starts_with(|d: char| d.is_ascii_digit()))
        {
            Kind::Number
        } else if matches!(word.as_str(), "nil" | "true" | "false") {
            Kind::Number
        } else if after_open && SPECIAL.contains(&word.as_str()) {
            Kind::Special
        } else {
            Kind::Plain
        };
        if kind != Kind::Plain {
            emit(start, i - start, kind);
        }
    }
    st
}

/// The index just past the closing quote of a string whose body starts at `from`, or None.
fn string_end(chars: &[char], from: usize) -> Option<usize> {
    let mut i = from;
    while i < chars.len() {
        match chars[i] {
            '\\' => i += 2,
            '"' => return Some(i + 1),
            _ => i += 1,
        }
    }
    None
}

/// Parinfer's indent mode: closing brackets at the end of a line follow the indentation of the lines after
/// it. Closers in the middle of a line stay; a closer that does not match is dropped. On the cursor line,
/// closers left of the cursor stay where they are, so typing is never fought. Returns the new lines.
pub fn parinfer_indent(lines: &[String], cursor: Option<(usize, usize)>) -> Vec<String> {
    let mut out: Vec<Vec<char>> = lines.iter().map(|l| l.chars().collect()).collect();
    // Open brackets: (column, closer).
    let mut stack: Vec<(usize, char)> = Vec::new();
    // Where the last code line's inferred closers go: (line, char index).
    let mut insert_at: Option<(usize, usize)> = None;
    let mut in_string = false;

    for li in 0..out.len() {
        let line = out[li].clone();
        let starts_in_string = in_string;
        // Indentation decides which open brackets close before this line.
        if !starts_in_string {
            let indent = line.iter().position(|c| !c.is_whitespace());
            if let Some(x) = indent {
                if line[x] != ';' {
                    let mut closers = String::new();
                    while let Some(&(col, close)) = stack.last() {
                        if col >= x {
                            closers.push(close);
                            stack.pop();
                        } else {
                            break;
                        }
                    }
                    if !closers.is_empty() {
                        if let Some((l, at)) = insert_at {
                            let at = at.min(out[l].len());
                            out[l].splice(at..at, closers.chars());
                            // A later insert on the same line goes after these.
                            insert_at = Some((l, at + closers.chars().count()));
                        }
                    }
                }
            }
        }

        // Scan the line: find the code part (before a comment) and drop its paren trail.
        let mut i = 0;
        let mut code_end = line.len();
        let mut new_line: Vec<char> = Vec::with_capacity(line.len());
        let mut kept_closer_positions: Vec<usize> = Vec::new();
        let cursor_x = match cursor {
            Some((cl, cx)) if cl == li => Some(cx),
            _ => None,
        };
        if starts_in_string {
            match string_end(&line, 0) {
                Some(e) => {
                    new_line.extend_from_slice(&line[..e]);
                    i = e;
                    in_string = false;
                }
                None => {
                    // The whole line is inside a string.
                    out[li] = line;
                    continue;
                }
            }
        }
        while i < line.len() {
            let c = line[i];
            if c == ';' {
                code_end = i;
                break;
            }
            if c == '\\' {
                let end = (i + 2).min(line.len());
                new_line.extend_from_slice(&line[i..end]);
                i = end;
                continue;
            }
            if c == '"' {
                match string_end(&line, i + 1) {
                    Some(e) => {
                        new_line.extend_from_slice(&line[i..e]);
                        i = e;
                    }
                    None => {
                        new_line.extend_from_slice(&line[i..]);
                        i = line.len();
                        in_string = true;
                    }
                }
                continue;
            }
            if let Some(close) = opener(c) {
                stack.push((i, close));
                new_line.push(c);
                i += 1;
                continue;
            }
            if is_closer(c) {
                // A closer in the trail (only closers and spaces up to the comment or line end) is dropped
                // and inferred again, unless it is left of the cursor.
                let rest_is_trail = line[i..]
                    .iter()
                    .take_while(|&&d| d != ';')
                    .all(|&d| is_closer(d) || d.is_whitespace());
                let held = cursor_x.is_some_and(|cx| i < cx);
                if rest_is_trail && !held {
                    i += 1;
                    continue;
                }
                if stack.last().map(|&(_, cl)| cl) == Some(c) {
                    stack.pop();
                    new_line.push(c);
                    kept_closer_positions.push(new_line.len());
                }
                i += 1;
                continue;
            }
            new_line.push(c);
            i += 1;
        }
        // Trim spaces the dropped trail left before a comment or the line end, but not left of the cursor.
        let comment: Vec<char> = if code_end < line.len() { line[code_end..].to_vec() } else { Vec::new() };
        let min_len = cursor_x.map(|cx| cx.min(new_line.len())).unwrap_or(0);
        let had_trail_space = new_line.last().is_some_and(|c| c.is_whitespace());
        while new_line.len() > min_len && new_line.last().is_some_and(|c| c.is_whitespace()) {
            new_line.pop();
        }
        let is_code = new_line.iter().any(|c| !c.is_whitespace());
        if is_code {
            insert_at = Some((li, new_line.len()));
        }
        if !comment.is_empty() {
            if is_code && (had_trail_space || !new_line.is_empty()) {
                new_line.push(' ');
            }
            new_line.extend(comment);
        }
        out[li] = new_line;
    }
    // Close whatever is still open at the end of the last code line.
    if !in_string && !stack.is_empty() {
        let closers: String = stack.iter().rev().map(|&(_, c)| c).collect();
        if let Some((l, at)) = insert_at {
            let at = at.min(out[l].len());
            out[l].splice(at..at, closers.chars());
        }
    }
    out.into_iter().map(|l| l.into_iter().collect()).collect()
}

/// The lines (start, end inclusive) of the top-level form around `line`: from the nearest line at or above it
/// that starts a top-level form (depth 0, not in a string, code in column 0) to the line before the next one.
pub fn top_level_form(lines: &[&str], line: usize) -> Option<(usize, usize)> {
    if lines.is_empty() {
        return None;
    }
    let starts = line_starts(lines);
    let starts_form = |i: usize| {
        let st = starts[i];
        let l = lines[i];
        st.depth == 0 && !st.in_string && l.starts_with(|c: char| !c.is_whitespace() && c != ';')
    };
    let line = line.min(lines.len() - 1);
    let start = (0..=line).rev().find(|&i| starts_form(i))?;
    let mut end = start;
    for i in start + 1..lines.len() {
        if starts_form(i) {
            break;
        }
        end = i;
    }
    // Drop trailing blank and comment-only lines.
    while end > start && lines[end].trim().is_empty() || end > start && lines[end].trim_start().starts_with(';') {
        end -= 1;
    }
    Some((start, end))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pi(src: &str) -> String {
        let lines: Vec<String> = src.lines().map(String::from).collect();
        parinfer_indent(&lines, None).join("\n")
    }

    #[test]
    fn closes_from_indentation() {
        assert_eq!(pi("(defn f [x]\n  (inc x"), "(defn f [x]\n  (inc x))");
        assert_eq!(pi("(let [a 1\n      b 2\n  (+ a b"), "(let [a 1\n      b 2]\n  (+ a b))");
    }

    #[test]
    fn dedent_moves_closers() {
        assert_eq!(pi("(defn f []\n  (foo))\n(bar"), "(defn f []\n  (foo))\n(bar)");
        assert_eq!(pi("(a\n  (b))\n  (c)"), "(a\n  (b)\n  (c))");
    }

    #[test]
    fn strings_and_comments_are_left_alone() {
        assert_eq!(pi("(str \"(\" ; a (\n  x"), "(str \"(\" ; a (\n  x)");
        assert_eq!(pi("(def s \"a\nb)\")"), "(def s \"a\nb)\")");
        assert_eq!(pi("(f 1) ; done"), "(f 1) ; done");
    }

    #[test]
    fn balanced_code_does_not_change() {
        let src = "(ns a.b\n  (:require [x :as y]))\n\n(defn g [s]\n  (assoc s :k {:a [1 2]}))";
        assert_eq!(pi(src), src);
    }

    #[test]
    fn cursor_holds_closers_left_of_it() {
        let lines = vec!["(foo)".to_string(), "  (bar".to_string()];
        // Cursor after "(foo)": the ) left of it stays, so bar is not pulled inside.
        assert_eq!(parinfer_indent(&lines, Some((0, 5))), vec!["(foo)", "  (bar)"]);
    }

    #[test]
    fn finds_the_top_level_form() {
        let lines = ["(ns a)", "", "(def speed", "  400)", ";; note", "(defn f []", "  1)"];
        assert_eq!(top_level_form(&lines, 3), Some((2, 3)));
        assert_eq!(top_level_form(&lines, 2), Some((2, 3)));
        assert_eq!(top_level_form(&lines, 6), Some((5, 6)));
        assert_eq!(top_level_form(&lines, 0), Some((0, 0)));
    }

    #[test]
    fn rainbow_depth_and_kinds() {
        let mut runs = Vec::new();
        scan_line("(defn f [x] :k 12 \"s\") ; c", LineStart::default(), &mut |c, n, k| runs.push((c, n, k)));
        assert!(runs.contains(&(0, 1, Kind::Bracket(0))));
        assert!(runs.contains(&(1, 4, Kind::Special)));
        assert!(runs.contains(&(8, 1, Kind::Bracket(1))));
        assert!(runs.contains(&(12, 2, Kind::Keyword)));
        assert!(runs.contains(&(15, 2, Kind::Number)));
        assert!(runs.contains(&(18, 3, Kind::Str)));
        assert!(runs.contains(&(21, 1, Kind::Bracket(0))));
        assert!(runs.contains(&(23, 3, Kind::Comment)));
        let st = line_starts(&["(a [b", "c] \"x", "y\")"]);
        assert_eq!(st[1], LineStart { depth: 2, in_string: false });
        assert_eq!(st[2], LineStart { depth: 1, in_string: true });
        assert_eq!(st[3], LineStart { depth: 0, in_string: false });
    }
}
