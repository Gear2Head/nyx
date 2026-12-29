//! The simple Markdown of an answer, cut into parts that are each shown their own way. Emphasis,
//! inline code, links and lists stay in the text for the window to draw; HTML never does.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Paragraphs and lists.
    Text,
    Heading,
    Code,
    Quote,
    Rule,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    pub kind: Kind,
    /// Markdown for the window to draw, or plain text for [`Kind::Code`].
    pub text: String,
    /// The language a code block names.
    pub label: String,
}

impl Block {
    fn new(kind: Kind, text: String) -> Self {
        Self {
            kind,
            text,
            label: String::new(),
        }
    }
}

/// The parts of `answer`, also of one that is still being written: an open code block goes on to
/// the end.
pub fn blocks(answer: &str) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut text: Vec<&str> = Vec::new();
    let lines: Vec<&str> = answer.lines().collect();
    let mut at = 0;
    while let Some(line) = lines.get(at) {
        let bare = line.trim();
        if let Some(fence) = Fence::open(line) {
            flush(&mut text, &mut blocks);
            let inside = &lines[at + 1..];
            let end = inside.iter().position(|line| fence.closes(line));
            let code = &inside[..end.unwrap_or(inside.len())];
            let mut block = Block::new(
                Kind::Code,
                code.iter()
                    .map(|line| fence.unindent(line))
                    .collect::<Vec<_>>()
                    .join("\n"),
            );
            block.label = fence.label;
            blocks.push(block);
            at += code.len() + 1 + usize::from(end.is_some());
            continue;
        }
        if let Some(heading) = heading(bare) {
            flush(&mut text, &mut blocks);
            blocks.push(Block::new(
                Kind::Heading,
                format!("**{}**", safe(&heading.replace("**", ""))),
            ));
        } else if rule(bare) {
            flush(&mut text, &mut blocks);
            blocks.push(Block::new(Kind::Rule, String::new()));
        } else if bare.starts_with('>') {
            flush(&mut text, &mut blocks);
            let rows = run(&lines[at..], |line| line.starts_with('>'));
            let quote: Vec<&str> = lines[at..at + rows]
                .iter()
                .map(|line| line.trim().trim_start_matches(['>', ' ']))
                .collect();
            blocks.push(Block::new(Kind::Quote, safe(quote.join("\n").trim())));
            at += rows;
            continue;
        } else if bare.starts_with('|') && lines.get(at + 1).is_some_and(|line| divides(line)) {
            flush(&mut text, &mut blocks);
            let rows = run(&lines[at..], |line| line.starts_with('|'));
            blocks.push(Block::new(Kind::Code, table(&lines[at..at + rows])));
            at += rows;
            continue;
        } else if bare.is_empty() && !text.iter().any(|line| item(line)) {
            // Within a list a blank line only loosens it.
            flush(&mut text, &mut blocks);
        } else if bare.is_empty() {
            let next = lines[at + 1..].iter().find(|line| !line.trim().is_empty());
            if !next.is_some_and(|line| item(line) || line.starts_with("  ")) {
                flush(&mut text, &mut blocks);
            }
        } else {
            text.push(line);
        }
        at += 1;
    }
    flush(&mut text, &mut blocks);
    blocks
}

fn flush(text: &mut Vec<&str>, blocks: &mut Vec<Block>) {
    let lines = std::mem::take(text);
    if lines.is_empty() {
        return;
    }
    let list = lines.iter().any(|line| item(line));
    let lines: Vec<&str> = lines
        .iter()
        // Outside a list an indented line would be taken for code.
        .map(|line| if list { line.trim_end() } else { line.trim() })
        .collect();
    blocks.push(Block::new(Kind::Text, safe(&lines.join("\n"))));
}

/// How many of `lines` from the first on are `like` it.
fn run(lines: &[&str], like: impl Fn(&str) -> bool) -> usize {
    lines
        .iter()
        .position(|line| !like(line.trim()))
        .unwrap_or(lines.len())
}

struct Fence {
    mark: char,
    size: usize,
    indent: usize,
    label: String,
}

impl Fence {
    fn open(line: &str) -> Option<Self> {
        let bare = line.trim_start();
        let mark = bare.chars().next().filter(|c| "`~".contains(*c))?;
        let size = bare.chars().take_while(|c| *c == mark).count();
        let label = bare[size..].trim();
        // "```x```" on one line is inline code.
        (size >= 3 && !label.contains('`')).then(|| Self {
            mark,
            size,
            indent: line.len() - bare.len(),
            label: label
                .split_whitespace()
                .next()
                .unwrap_or_default()
                .chars()
                .take(20)
                .collect(),
        })
    }

    fn closes(&self, line: &str) -> bool {
        let bare = line.trim();
        bare.len() >= self.size && bare.chars().all(|c| c == self.mark)
    }

    /// `line` without the indentation the fence itself has, as one inside a list does.
    fn unindent<'a>(&self, line: &'a str) -> &'a str {
        let spaces = line
            .bytes()
            .take(self.indent)
            .take_while(u8::is_ascii_whitespace)
            .count();
        &line[spaces..]
    }
}

fn heading(line: &str) -> Option<&str> {
    let level = line.bytes().take_while(|b| *b == b'#').count();
    let text = line[level..]
        .strip_prefix(' ')?
        .trim()
        .trim_end_matches('#')
        .trim();
    ((1..=6).contains(&level) && !text.is_empty()).then_some(text)
}

fn rule(line: &str) -> bool {
    let mut marks = line.chars().filter(|c| !c.is_whitespace());
    let Some(first) = marks.next().filter(|c| "-*_".contains(*c)) else {
        return false;
    };
    let rest: Vec<char> = marks.collect();
    rest.len() >= 2 && rest.iter().all(|c| *c == first)
}

/// Whether `line` begins an item of a list.
fn item(line: &str) -> bool {
    let line = line.trim_start();
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    ["- ", "* ", "+ "].iter().any(|mark| line.starts_with(mark))
        || ((1..=9).contains(&digits)
            && [". ", ") "]
                .iter()
                .any(|mark| line[digits..].starts_with(mark)))
}

/// The line under the head of a table.
fn divides(line: &str) -> bool {
    let line = line.trim();
    line.starts_with('|') && line.contains('-') && line.chars().all(|c| "|-: ".contains(c))
}

/// A table with its columns in line, for a font whose letters are all as wide.
fn table(lines: &[&str]) -> String {
    let rows: Vec<Vec<String>> = lines
        .iter()
        .filter(|line| !divides(line))
        .map(|line| {
            let line = line.trim().trim_matches('|');
            line.split('|')
                .map(|cell| cell.trim().replace("**", "").replace('`', ""))
                .collect()
        })
        .collect();
    let columns = rows.iter().map(Vec::len).max().unwrap_or_default();
    let width = |column: usize| {
        let cells = rows.iter().filter_map(|row| row.get(column));
        cells.map(|cell| cell.chars().count()).max().unwrap_or(0)
    };
    let widths: Vec<usize> = (0..columns).map(width).collect();
    let line = |row: &Vec<String>| {
        let cells: Vec<String> = row
            .iter()
            .zip(&widths)
            .map(|(cell, width)| format!("{cell:<width$}"))
            .collect();
        cells.join("  ").trim_end().to_owned()
    };
    let mut shown: Vec<String> = rows.iter().map(line).collect();
    if shown.len() > 1 {
        let total = widths.iter().sum::<usize>() + 2 * columns.saturating_sub(1);
        shown.insert(1, "─".repeat(total));
    }
    shown.join("\n")
}

/// `text` with nothing in it that the window would take for HTML or a picture. What stands in
/// inline code is shown as written, so it stays.
fn safe(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        if c == '`' {
            let ticks = rest.bytes().take_while(|b| *b == b'`').count();
            let end = code_end(&rest[ticks..], ticks).map_or(ticks, |end| ticks + end);
            out.push_str(&rest[..end]);
            rest = &rest[end..];
            continue;
        }
        if c == '\\' {
            // Whatever it escapes stays escaped, but a "<" must not lose its own mark.
            let next = rest[1..].chars().next();
            if let Some(next) = next.filter(char::is_ascii_punctuation) {
                out.push(c);
                out.push(next);
                rest = &rest[1 + next.len_utf8()..];
                continue;
            }
        }
        match c {
            '<' => out.push_str("\\<"),
            // A picture becomes its description, nothing is loaded.
            '!' if rest.starts_with("![") => {}
            c => out.push(c),
        }
        rest = &rest[c.len_utf8()..];
    }
    out
}

/// Where the inline code that `text` goes on with ends, past its `ticks` closing marks.
fn code_end(text: &str, ticks: usize) -> Option<usize> {
    let mut at = 0;
    while let Some(next) = text[at..].find('`') {
        let from = at + next;
        let size = text[from..].bytes().take_while(|b| *b == b'`').count();
        at = from + size;
        if size == ticks {
            return Some(at);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cut(answer: &str) -> Vec<(Kind, String)> {
        blocks(answer)
            .into_iter()
            .map(|block| (block.kind, block.text))
            .collect()
    }

    fn one(kind: Kind, text: &str) -> (Kind, String) {
        (kind, text.to_owned())
    }

    #[test]
    fn an_answer_is_cut_into_its_parts() {
        let answer =
            "# Başlık\nİlk satır\n  ikinci\n\n- bir\n- **iki**\n\n> alıntı\n> devam\n\n---\nSon";
        assert_eq!(
            cut(answer),
            [
                one(Kind::Heading, "**Başlık**"),
                one(Kind::Text, "İlk satır\nikinci"),
                one(Kind::Text, "- bir\n- **iki**"),
                one(Kind::Quote, "alıntı\ndevam"),
                one(Kind::Rule, ""),
                one(Kind::Text, "Son"),
            ]
        );
    }

    #[test]
    fn code_is_kept_as_written() {
        let found = blocks("Şu:\n```rust ignore\nfn a() {\n\n    <b>\n}\n```\nbitti");
        assert_eq!(found[1].kind, Kind::Code);
        assert_eq!(found[1].label, "rust");
        assert_eq!(found[1].text, "fn a() {\n\n    <b>\n}");
        assert_eq!(found[2].text, "bitti");
    }

    #[test]
    fn a_block_still_being_written_goes_on_to_the_end() {
        assert_eq!(cut("```py\nx = 1"), [one(Kind::Code, "x = 1")]);
        assert_eq!(cut("```"), [one(Kind::Code, "")]);
        assert_eq!(cut(""), []);
    }

    #[test]
    fn a_fence_inside_a_longer_one_or_a_list_does_not_end_it() {
        assert_eq!(cut("````\n```\n````"), [one(Kind::Code, "```")]);
        assert_eq!(
            cut("1. bak:\n   ```\n   a\n     b\n   ```"),
            [one(Kind::Text, "1. bak:"), one(Kind::Code, "a\n  b")]
        );
        assert_eq!(cut("```x``` ve"), [one(Kind::Text, "```x``` ve")]);
    }

    #[test]
    fn a_loose_list_stays_one_part() {
        assert_eq!(
            cut("1. bir\n\n2. iki\n\nson"),
            [one(Kind::Text, "1. bir\n2. iki"), one(Kind::Text, "son")]
        );
    }

    #[test]
    fn html_and_pictures_become_text() {
        assert_eq!(
            cut("<font color=\"red\">a</font> ![x](https://e.com/p.png) `<b>` \\<i> 3 < 4")[0].1,
            "\\<font color=\"red\">a\\</font> [x](https://e.com/p.png) `<b>` \\<i> 3 \\< 4"
        );
        assert_eq!(cut("`açık < kalan")[0].1, "`açık \\< kalan");
        assert_eq!(cut("son \\")[0].1, "son \\");
    }

    #[test]
    fn a_table_gets_its_columns_in_line() {
        assert_eq!(
            cut("| Ad | Yaş |\n|:--|--:|\n| **Ali** | 5 |\n| Ayşegül | 12 |"),
            [one(
                Kind::Code,
                "Ad       Yaş\n────────────\nAli      5\nAyşegül  12"
            )]
        );
        assert_eq!(cut("| tek satır")[0].0, Kind::Text);
    }
}
