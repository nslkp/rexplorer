//! Content of office documents: their text as Markdown, their sheets as tables.

use std::collections::HashMap;
use std::fmt::Write;
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;

use roxmltree::{Document, Node};
use zip::ZipArchive;

/// Larger parts are left alone: this is a glance.
const PART: u64 = 40 << 20;
const TEXT: usize = 60_000;
const ROWS: usize = 2_000;
const COLUMNS: usize = 60;
/// Longest text of a cell.
const CELL: usize = 120;

/// Rows of cells. Every row has the same length.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Table {
    pub rows: Vec<Vec<String>>,
    /// Longest text of each column, in characters.
    pub widths: Vec<usize>,
}

impl Table {
    fn new(mut rows: Vec<Vec<String>>) -> Option<Self> {
        while rows
            .last()
            .is_some_and(|row| row.iter().all(String::is_empty))
        {
            rows.pop();
        }
        let filled = |row: &Vec<String>| {
            row.iter()
                .rposition(|cell| !cell.is_empty())
                .map_or(0, |last| last + 1)
        };
        let count = rows.iter().map(filled).max()?.min(COLUMNS);
        for cell in rows.iter_mut().flatten() {
            if cell.contains(['\n', '\r', '\t']) {
                *cell = cell.split_whitespace().collect::<Vec<_>>().join(" ");
            }
            if let Some((end, _)) = cell.char_indices().nth(CELL) {
                cell.truncate(end);
                cell.push('…');
            }
        }
        for row in &mut rows {
            row.resize(count, String::new());
        }
        let widths = (0..count)
            .map(|column| {
                let lengths = rows.iter().map(|row| row[column].chars().count());
                lengths.max().unwrap_or_default()
            })
            .collect();
        (count > 0).then_some(Self { rows, widths })
    }
}

/// Values separated by commas, or by what the first line suggests.
pub fn separated(text: &str) -> Option<Table> {
    let first = text.lines().next()?;
    let separator = ['\t', ';', ',', '|']
        .into_iter()
        .max_by_key(|separator| first.matches(*separator).count())?;
    let mut rows = vec![vec![String::new()]];
    let mut is_quoted = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        let is_full = rows.len() == ROWS;
        let row = rows.last_mut()?;
        let cell = row.last_mut()?;
        match c {
            '"' if is_quoted && chars.next_if_eq(&'"').is_some() => cell.push('"'),
            '"' if is_quoted || cell.is_empty() => is_quoted = !is_quoted,
            c if is_quoted => cell.push(c),
            '\r' => {}
            '\n' if is_full => break,
            '\n' => rows.push(vec![String::new()]),
            c if c == separator => row.push(String::new()),
            c => cell.push(c),
        }
    }
    Table::new(rows)
}

type Archive = ZipArchive<BufReader<File>>;

fn part(archive: &mut Archive, name: &str) -> Option<String> {
    let file = archive.by_name(name).ok()?;
    if file.size() > PART {
        return None;
    }
    let mut text = String::new();
    file.take(PART).read_to_string(&mut text).ok()?;
    Some(text)
}

fn open(path: &Path) -> Option<Archive> {
    ZipArchive::new(BufReader::new(File::open(path).ok()?)).ok()
}

fn attribute<'a>(node: Node<'a, '_>, name: &str) -> Option<&'a str> {
    node.attributes()
        .find(|attribute| attribute.name() == name)
        .map(|attribute| attribute.value())
}

fn child<'a, 'i>(node: Node<'a, 'i>, name: &str) -> Option<Node<'a, 'i>> {
    node.children()
        .find(|child| child.tag_name().name() == name)
}

/// Every element called `name` below `node`.
fn all<'a, 'i>(node: Node<'a, 'i>, name: &'static str) -> impl Iterator<Item = Node<'a, 'i>> {
    node.descendants()
        .filter(move |node| node.is_element() && node.tag_name().name() == name)
}

// Text -------------------------------------------------------------------------------------------

/// Text of a document, as Markdown.
pub fn document(path: &Path, extension: &str) -> Option<String> {
    let mut archive = open(path)?;
    let text = match extension {
        "docx" | "docm" | "dotx" => word(&mut archive)?,
        "pptx" | "pptm" | "ppsx" => slides(&mut archive)?,
        "odt" | "odp" => open_document(&part(&mut archive, "content.xml")?)?,
        _ => return None,
    };
    (!text.trim().is_empty()).then_some(text)
}

/// Keeps Markdown from seeing its own signs in ordinary text.
fn escape(text: &str, out: &mut String) {
    for c in text.chars() {
        if r"\`*_{}[]<>#|~$".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
}

fn word(archive: &mut Archive) -> Option<String> {
    let styles = part(archive, "word/styles.xml").unwrap_or_default();
    let text = part(archive, "word/document.xml")?;
    let document = Document::parse(&text).ok()?;
    let styles = Document::parse(&styles).ok();
    // The names of the styles change with the language, not their level.
    let levels: HashMap<&str, usize> = styles
        .iter()
        .flat_map(|styles| all(styles.root(), "style"))
        .filter_map(|style| {
            let id = attribute(style, "styleId")?;
            if id == "Title" || id == "Titre" {
                return Some((id, 1));
            }
            let level = attribute(all(style, "outlineLvl").next()?, "val")?;
            Some((id, level.parse::<usize>().ok()? + 1))
        })
        .collect();

    let mut out = String::new();
    for block in all(document.root(), "body").next()?.children() {
        if out.len() > TEXT {
            break;
        }
        match block.tag_name().name() {
            "p" => {
                let properties = child(block, "pPr");
                let level = properties
                    .and_then(|properties| child(properties, "pStyle"))
                    .and_then(|style| levels.get(attribute(style, "val")?));
                let is_item = properties.is_some_and(|node| child(node, "numPr").is_some());
                let content = paragraph(block, level.is_none());
                if content.trim().is_empty() {
                    continue;
                }
                if let Some(level) = level {
                    out.extend(std::iter::repeat_n('#', (*level).min(6)));
                    out.push(' ');
                } else if is_item {
                    out.push_str("- ");
                }
                out.push_str(content.trim());
                out.push_str("\n\n");
            }
            "tbl" => word_table(block, &mut out),
            _ => {}
        }
    }
    Some(out)
}

fn paragraph(node: Node<'_, '_>, with_bold: bool) -> String {
    let mut out = String::new();
    for run in all(node, "r") {
        let mut text = String::new();
        for piece in run.children() {
            match piece.tag_name().name() {
                "t" => escape(piece.text().unwrap_or_default(), &mut text),
                "tab" | "br" => text.push(' '),
                _ => {}
            }
        }
        let is_bold = with_bold
            && child(run, "rPr")
                .and_then(|properties| child(properties, "b"))
                .is_some_and(|bold| !matches!(attribute(bold, "val"), Some("0" | "false")));
        let inner = text.trim();
        if is_bold && !inner.is_empty() {
            // The signs have to touch the words.
            let start = &text[..text.len() - text.trim_start().len()];
            let end = &text[text.trim_end().len()..];
            let _ = write!(out, "{start}**{inner}**{end}");
        } else {
            out.push_str(&text);
        }
    }
    out.replace("****", "")
}

fn word_table(table: Node<'_, '_>, out: &mut String) {
    for (index, row) in table
        .children()
        .filter(|node| node.tag_name().name() == "tr")
        .enumerate()
    {
        let cells: Vec<String> = row
            .children()
            .filter(|node| node.tag_name().name() == "tc")
            .map(|cell| {
                let lines: Vec<String> =
                    all(cell, "p").map(|line| paragraph(line, false)).collect();
                lines.join(" ")
            })
            .collect();
        let _ = writeln!(out, "| {} |", cells.join(" | "));
        if index == 0 {
            let _ = writeln!(out, "|{}", " --- |".repeat(cells.len()));
        }
    }
    out.push('\n');
}

fn slides(archive: &mut Archive) -> Option<String> {
    let mut out = String::new();
    for number in 1.. {
        let Some(text) = part(archive, &format!("ppt/slides/slide{number}.xml")) else {
            break;
        };
        if out.len() > TEXT {
            break;
        }
        let slide = Document::parse(&text).ok()?;
        let mut lines = all(slide.root(), "p").filter_map(|line| {
            let mut text = String::new();
            for piece in all(line, "t") {
                escape(piece.text().unwrap_or_default(), &mut text);
            }
            (!text.trim().is_empty()).then_some(text)
        });
        let _ = writeln!(out, "## {number}. {}\n", lines.next().unwrap_or_default());
        for line in lines {
            let _ = writeln!(out, "{line}\n");
        }
    }
    (!out.is_empty()).then_some(out)
}

fn open_document(text: &str) -> Option<String> {
    let document = Document::parse(text).ok()?;
    let mut out = String::new();
    for node in document.descendants() {
        let name = node.tag_name().name();
        if out.len() > TEXT {
            break;
        }
        if !matches!(name, "h" | "p") || node.ancestors().skip(1).any(|up| up.has_tag_name("p")) {
            continue;
        }
        let mut line = String::new();
        for piece in node.descendants() {
            if piece.is_text() {
                escape(piece.text().unwrap_or_default(), &mut line);
            } else if matches!(piece.tag_name().name(), "s" | "tab" | "line-break") {
                line.push(' ');
            }
        }
        if line.trim().is_empty() {
            continue;
        }
        let level = attribute(node, "outline-level").and_then(|level| level.parse().ok());
        if name == "h" {
            out.extend(std::iter::repeat_n('#', level.unwrap_or(2).clamp(1, 6)));
            out.push(' ');
        } else if node
            .ancestors()
            .any(|up| up.tag_name().name() == "list-item")
        {
            out.push_str("- ");
        }
        let _ = writeln!(out, "{}\n", line.trim());
    }
    Some(out)
}

// Sheets -----------------------------------------------------------------------------------------

/// First sheet of a workbook.
pub fn sheet(path: &Path, extension: &str) -> Option<Table> {
    let mut archive = open(path)?;
    match extension {
        "xlsx" | "xlsm" => excel(&mut archive),
        "ods" => open_sheet(&part(&mut archive, "content.xml")?),
        _ => None,
    }
}

fn excel(archive: &mut Archive) -> Option<Table> {
    let shared = part(archive, "xl/sharedStrings.xml").unwrap_or_default();
    let styles = part(archive, "xl/styles.xml").unwrap_or_default();
    let name = first_sheet(archive).unwrap_or_else(|| "xl/worksheets/sheet1.xml".to_owned());
    let sheet = part(archive, &name)?;

    let joined = |node| {
        all(node, "t")
            .filter_map(|text| text.text())
            .collect::<String>()
    };
    let shared = Document::parse(&shared).ok();
    let shared: Vec<String> = shared
        .iter()
        .flat_map(|shared| all(shared.root(), "si"))
        .map(joined)
        .collect();
    let dates = date_styles(&styles);

    let sheet = Document::parse(&sheet).ok()?;
    let mut rows: Vec<Vec<String>> = Vec::new();
    for row in all(sheet.root(), "row") {
        // Empty rows are left out of the file.
        let index = attribute(row, "r")
            .and_then(|index| index.parse::<usize>().ok())
            .map_or(rows.len(), |index| index.saturating_sub(1));
        if index >= ROWS {
            break;
        }
        let mut cells = Vec::new();
        for cell in all(row, "c") {
            let column = attribute(cell, "r").map_or(cells.len(), column);
            if column >= COLUMNS {
                break;
            }
            let value = child(cell, "v")
                .and_then(|value| value.text())
                .unwrap_or_default();
            let style = attribute(cell, "s").and_then(|style| style.parse::<usize>().ok());
            let text = match attribute(cell, "t") {
                Some("s") => value
                    .parse::<usize>()
                    .ok()
                    .and_then(|index| shared.get(index).cloned())
                    .unwrap_or_default(),
                Some("inlineStr") => joined(cell),
                Some("b") => (if value == "1" { "✓" } else { "✗" }).to_owned(),
                None | Some("n") if style.is_some_and(|style| dates.get(style) == Some(&true)) => {
                    date(value).unwrap_or_else(|| value.to_owned())
                }
                None | Some("n") => number(value),
                Some(_) => value.to_owned(),
            };
            cells.resize(cells.len().max(column + 1), String::new());
            cells[column] = text;
        }
        rows.resize(rows.len().max(index + 1), Vec::new());
        rows[index] = cells;
    }
    Table::new(rows)
}

/// Where the first sheet is: the order of the files is not the order of the tabs.
fn first_sheet(archive: &mut Archive) -> Option<String> {
    let workbook = part(archive, "xl/workbook.xml")?;
    let links = part(archive, "xl/_rels/workbook.xml.rels")?;
    let workbook = Document::parse(&workbook).ok()?;
    let id = all(workbook.root(), "sheet")
        .next()?
        .attributes()
        .find(|attribute| attribute.name() == "id" && attribute.namespace().is_some())?
        .value();
    let links = Document::parse(&links).ok()?;
    let target = all(links.root(), "Relationship")
        .find(|link| attribute(*link, "Id") == Some(id))
        .and_then(|link| attribute(link, "Target"))?;
    Some(match target.strip_prefix('/') {
        Some(target) => target.to_owned(),
        None => format!("xl/{target}"),
    })
}

/// Column of a cell such as `B12`, counted from 0.
fn column(cell: &str) -> usize {
    cell.bytes()
        .take_while(u8::is_ascii_alphabetic)
        .fold(0_usize, |column, letter| {
            column
                .saturating_mul(26)
                .saturating_add(usize::from(letter.to_ascii_uppercase() - b'A') + 1)
        })
        .saturating_sub(1)
}

/// Computers write `0.30000000000000004` where people read `0.3`.
fn number(value: &str) -> String {
    match value.parse::<f64>() {
        Ok(number) if value.contains('.') && value.len() > 12 => {
            let text = format!("{number:.10}");
            text.trim_end_matches('0').trim_end_matches('.').to_owned()
        }
        _ => value.to_owned(),
    }
}

/// Which styles of cells are dates: they are plain numbers otherwise.
fn date_styles(styles: &str) -> Vec<bool> {
    let Ok(styles) = Document::parse(styles) else {
        return Vec::new();
    };
    let custom: HashMap<&str, bool> = all(styles.root(), "numFmt")
        .filter_map(|format| {
            let code = attribute(format, "formatCode")?.to_lowercase();
            // Words between quotes and colors between brackets are no part of the date.
            let is_date = code
                .split('"')
                .step_by(2)
                .any(|part| part.contains("yy") || part.contains("dd") || part.contains("d/m"));
            Some((attribute(format, "numFmtId")?, is_date))
        })
        .collect();
    let Some(formats) = all(styles.root(), "cellXfs").next() else {
        return Vec::new();
    };
    all(formats, "xf")
        .map(|format| {
            let id = attribute(format, "numFmtId").unwrap_or("0");
            custom
                .get(id)
                .copied()
                .unwrap_or_else(|| matches!(id.parse::<u32>(), Ok(14..=17 | 22)))
        })
        .collect()
}

/// Excel counts the days since 1900, with one day that never existed.
fn date(value: &str) -> Option<String> {
    let days = value.split('.').next()?.parse::<i64>().ok()?;
    let days = u64::try_from(days - 25_569).ok()?;
    let (mut year, mut left) = (1970, days);
    let is_leap = |year: u64| {
        year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400))
    };
    loop {
        let length = if is_leap(year) { 366 } else { 365 };
        if left < length {
            break;
        }
        left -= length;
        year += 1;
        if year > 9999 {
            return None;
        }
    }
    let february = if is_leap(year) { 29 } else { 28 };
    let mut month = 1;
    for length in [31, february, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31] {
        if left < length {
            break;
        }
        left -= length;
        month += 1;
    }
    Some(format!("{year:04}-{month:02}-{:02}", left + 1))
}

fn open_sheet(text: &str) -> Option<Table> {
    let document = Document::parse(text).ok()?;
    let table = all(document.root(), "table").next()?;
    let mut rows = Vec::new();
    let repeated = |node, name| {
        attribute(node, name)
            .and_then(|count| count.parse::<usize>().ok())
            .unwrap_or(1)
    };
    for row in all(table, "table-row") {
        let mut cells = Vec::new();
        for cell in row.children().filter(Node::is_element) {
            let text: Vec<String> = all(cell, "p")
                .map(|line| {
                    line.descendants()
                        .filter_map(|node| node.text().filter(|_| node.is_text()))
                        .collect()
                })
                .collect();
            // The empty end of a row counts thousands of cells.
            let count = repeated(cell, "number-columns-repeated").min(COLUMNS - cells.len());
            cells.extend(std::iter::repeat_n(text.join(" "), count));
        }
        let count = repeated(row, "number-rows-repeated").min(ROWS - rows.len());
        rows.extend(std::iter::repeat_n(cells, count));
        if rows.len() == ROWS {
            break;
        }
    }
    Table::new(rows)
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;

    use zip::write::SimpleFileOptions;

    use super::*;
    use crate::folder::tests::Sandbox;

    fn office(path: &Path, parts: &[(&str, &str)]) {
        let mut archive = zip::ZipWriter::new(File::create(path).unwrap());
        for (name, content) in parts {
            archive
                .start_file(*name, SimpleFileOptions::default())
                .unwrap();
            archive.write_all(content.as_bytes()).unwrap();
        }
        archive.finish().unwrap();
    }

    #[test]
    fn reads_separated_values() {
        let table = separated("nom;prix\r\n\"a; \"\"b\"\"\";12,5\r\n\r\n").unwrap();
        assert_eq!(table.rows, [["nom", "prix"], ["a; \"b\"", "12,5"]]);
        assert_eq!(table.widths, [6, 4]);
        assert_eq!(separated("a,b\n1").unwrap().rows[1], ["1", ""]);
        assert!(separated("").is_none());
    }

    #[test]
    fn reads_a_word_document() {
        let sandbox = Sandbox::new("office-word");
        let path = sandbox.0.join("a.docx");
        office(
            &path,
            &[
                (
                    "word/styles.xml",
                    r#"<w:styles xmlns:w="w"><w:style w:styleId="Titre1"><w:pPr><w:outlineLvl w:val="0"/></w:pPr></w:style></w:styles>"#,
                ),
                (
                    "word/document.xml",
                    r#"<w:document xmlns:w="w"><w:body>
                    <w:p><w:pPr><w:pStyle w:val="Titre1"/></w:pPr><w:r><w:rPr><w:b/></w:rPr><w:t>Bonjour</w:t></w:r></w:p>
                    <w:p><w:r><w:t xml:space="preserve">un </w:t></w:r><w:r><w:rPr><w:b/></w:rPr><w:t xml:space="preserve">mot </w:t></w:r><w:r><w:t>*fort*</w:t></w:r></w:p>
                    <w:p><w:pPr><w:numPr/></w:pPr><w:r><w:t>point</w:t></w:r></w:p>
                    <w:tbl><w:tr><w:tc><w:p><w:r><w:t>a</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>b</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
                    </w:body></w:document>"#,
                ),
            ],
        );
        assert_eq!(
            document(&path, "docx").unwrap(),
            "# Bonjour\n\nun **mot** \\*fort\\*\n\n- point\n\n| a | b |\n| --- | --- |\n\n"
        );
    }

    #[test]
    fn reads_a_workbook() {
        let sandbox = Sandbox::new("office-excel");
        let path = sandbox.0.join("a.xlsx");
        office(
            &path,
            &[
                (
                    "xl/workbook.xml",
                    r#"<workbook xmlns:r="r"><sheets><sheet name="B" sheetId="2" r:id="rId7"/></sheets></workbook>"#,
                ),
                (
                    "xl/_rels/workbook.xml.rels",
                    r#"<Relationships><Relationship Id="rId7" Target="worksheets/sheet4.xml"/></Relationships>"#,
                ),
                (
                    "xl/sharedStrings.xml",
                    "<sst><si><t>Nom</t></si><si><r><t>É</t></r><r><t>té</t></r></si></sst>",
                ),
                (
                    "xl/styles.xml",
                    r#"<styleSheet><numFmts><numFmt numFmtId="170" formatCode="dd/mm/yyyy"/></numFmts><cellXfs><xf numFmtId="0"/><xf numFmtId="170"/></cellXfs></styleSheet>"#,
                ),
                (
                    "xl/worksheets/sheet4.xml",
                    r#"<worksheet><sheetData><row r="1"><c r="A1" t="s"><v>0</v></c></row>
                    <row r="3"><c r="B3" t="s"><v>1</v></c><c r="C3" s="1"><v>45352</v></c><c r="D3"><v>0.30000000000000004</v></c></row></sheetData></worksheet>"#,
                ),
            ],
        );
        let table = sheet(&path, "xlsx").unwrap();
        assert_eq!(table.rows[0], ["Nom", "", "", ""]);
        assert_eq!(table.rows[2], ["", "Été", "2024-03-01", "0.3"]);
        assert_eq!(column("AB12"), 27);
    }

    #[test]
    fn reads_open_documents() {
        let text = open_document(
            r#"<d xmlns:t="t"><t:h t:outline-level="2">Titre</t:h><t:p>un<t:s/>deux</t:p></d>"#,
        );
        assert_eq!(text.as_deref(), Some("## Titre\n\nun deux\n\n"));
        let table = open_sheet(
            r#"<d xmlns:t="t"><t:table><t:table-row><t:table-cell><t:p>a</t:p></t:table-cell><t:table-cell t:number-columns-repeated="16000"/></t:table-row><t:table-row t:number-rows-repeated="1000000"><t:table-cell/></t:table-row></t:table></d>"#,
        )
        .unwrap();
        assert_eq!(table.rows, [["a"]]);
    }
}
