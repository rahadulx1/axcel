use axcel_core::{BorderStyle, HAlign, Rotation, Underline, VAlign};

use super::*;

/// A cell's input as it is typed, by its place in the block.
fn input(cells: &[(CellRef, CellInput)], p: &Pasted, row: u32, col: u32) -> String {
    let at = CellRef::new(p.range.start.row + row, p.range.start.col + col);
    match cells.iter().find(|(a, _)| *a == at) {
        Some((_, CellInput::Typed(text))) => text.clone(),
        Some((_, CellInput::Number { value, .. })) => value.to_string(),
        Some((_, other)) => format!("{other:?}"),
        None => String::new(),
    }
}

/// How the cells look where they are painted, from A1.
fn painted(p: &Pasted) -> (Book, axcel_core::SheetId) {
    let mut book = Book::new();
    let sheet = book.sheet_ids()[0];
    let dest = CellRange::new(
        CellRef::new(0, 0),
        CellRef::new(p.range.rows() - 1, p.range.cols() - 1),
    );
    let all = axcel_core::paint::PaintOptions::ALL;
    book.paint_copied(&p.formats, sheet, dest, all).unwrap();
    (book, sheet)
}

fn code(book: &Book, sheet: axcel_core::SheetId, row: u32, col: u32) -> String {
    let format = book.format_at(sheet, CellRef::new(row, col));
    format.map_or("General", |f| f.code()).to_owned()
}

use axcel_core::Book;

/// As Excel for Windows writes it: formulas relative, values in full.
const XML: &str = r##"<?xml version="1.0"?>
<?mso-application progid="Excel.Sheet"?>
<Workbook xmlns="urn:schemas-microsoft-com:office:spreadsheet"
 xmlns:o="urn:schemas-microsoft-com:office:office"
 xmlns:x="urn:schemas-microsoft-com:office:excel"
 xmlns:ss="urn:schemas-microsoft-com:office:spreadsheet"
 xmlns:html="http://www.w3.org/TR/REC-html40">
 <Styles>
  <Style ss:ID="Default" ss:Name="Normal">
   <Alignment ss:Vertical="Bottom"/><Borders/>
   <Font ss:FontName="Aptos Narrow" x:Family="Swiss" ss:Size="12" ss:Color="#000000"/>
   <Interior/><NumberFormat/><Protection/>
  </Style>
  <Style ss:ID="s16" ss:Name="Percent"><NumberFormat ss:Format="0%"/></Style>
  <Style ss:ID="s62">
   <Alignment ss:Horizontal="Center" ss:Vertical="Center" ss:WrapText="1"/>
   <Borders>
    <Border ss:Position="Bottom" ss:LineStyle="Continuous" ss:Weight="2"/>
    <Border ss:Position="Left" ss:LineStyle="Dash" ss:Weight="1" ss:Color="#FF0000"/>
   </Borders>
   <Font ss:FontName="Arial" x:Family="Swiss" ss:Size="14" ss:Color="#FFFFFF" ss:Bold="1"/>
   <Interior ss:Color="#4472C4" ss:Pattern="Solid"/>
  </Style>
  <Style ss:ID="s63"><NumberFormat ss:Format="&quot;$&quot;#,##0.00"/></Style>
  <Style ss:ID="s64"><NumberFormat ss:Format="Short Date"/></Style>
  <Style ss:ID="s65" ss:Parent="s16"><Font ss:FontName="Aptos Narrow" ss:Size="12" ss:Color="#000000" ss:Underline="Single"/></Style>
  <Style ss:ID="s66"><NumberFormat ss:Format="@"/></Style>
 </Styles>
 <Worksheet ss:Name="Sheet1">
  <Table ss:ExpandedColumnCount="4" ss:ExpandedRowCount="6" ss:DefaultRowHeight="16">
   <Column ss:Index="2" ss:AutoFitWidth="0" ss:Width="120"/>
   <Row ss:Height="30">
    <Cell ss:StyleID="s62" ss:MergeAcross="1"><Data ss:Type="String">Total &amp; tax</Data></Cell>
    <Cell ss:Index="4" ss:StyleID="s66"><Data ss:Type="String">00123</Data></Cell>
   </Row>
   <Row>
    <Cell ss:StyleID="s63"><Data ss:Type="Number">1234.56789</Data></Cell>
    <Cell ss:StyleID="s64"><Data ss:Type="DateTime">2026-01-31T12:00:00.000</Data></Cell>
    <Cell ss:StyleID="s65" ss:Formula="=RC[-2]*2"><Data ss:Type="Number">2469.13578</Data></Cell>
    <Cell ss:Formula="=Other!R1C1"><Data ss:Type="Number">7</Data></Cell>
   </Row>
   <Row ss:Index="4">
    <Cell><Data ss:Type="Boolean">1</Data></Cell>
    <Cell><Data ss:Type="Error">#N/A</Data></Cell>
    <Cell ss:Formula="=MyName+1"><Data ss:Type="Number">8</Data></Cell>
    <Cell><ss:Data ss:Type="String" xmlns="http://www.w3.org/TR/REC-html40">a<B>b</B><Font html:Color="#FF0000">c</Font></ss:Data><Comment ss:Author="Ann"><ss:Data xmlns="http://www.w3.org/TR/REC-html40"><B>Look</B> here</ss:Data></Comment></Cell>
   </Row>
   <Row>
    <Cell ss:HRef="https://example.com/a" x:HRefScreenTip="Tip"><Data ss:Type="String">link</Data></Cell>
    <Cell ss:HRef="file:///C:/secret"><Data ss:Type="String">file</Data></Cell>
    <Cell ss:Formula="=SUM(R[-3]C[-2]:R[-3]C[-1])"><Data ss:Type="Number">3</Data></Cell>
    <Cell ss:ArrayRange="RC:R[1]C" ss:Formula="=R[-4]C"><Data ss:Type="Number">9</Data></Cell>
   </Row>
   <Row><Cell ss:Index="4"><Data ss:Type="Number">10</Data></Cell></Row>
  </Table>
 </Worksheet>
</Workbook>"##;

#[test]
fn excels_xml_brings_values_formulas_and_looks() {
    let p = from_xml(XML).unwrap();
    assert_eq!((p.range.rows(), p.range.cols()), (6, 4));
    let typed = |r, c| input(&p.cells, &p, r, c);
    let value = |r, c| input(&p.values, &p, r, c);
    assert_eq!(typed(0, 0), "Total & tax");
    assert_eq!(typed(0, 3), "'00123");
    // In full, not as shown.
    assert_eq!(typed(1, 0), "1234.56789");
    assert_eq!(typed(1, 1), "46053.5");
    // A formula, with the value Excel had for it.
    let here = p.range.start.offset(1, 0);
    assert_eq!(typed(1, 2), format!("={here}*2"));
    assert_eq!(value(1, 2), "2469.13578");
    // What another sheet, a name or an array gave stays as its value.
    assert_eq!(typed(1, 3), "7");
    assert_eq!(typed(3, 2), "8");
    assert_eq!((typed(4, 3), typed(5, 3)), ("9".into(), "10".into()));
    assert_eq!((typed(3, 0), typed(3, 1)), ("TRUE".into(), "#N/A".into()));
    assert!(typed(4, 2).starts_with("=SUM("));

    let runs = &p.rich[0].1.runs;
    let texts: Vec<&str> = runs.iter().map(|r| r.text.as_str()).collect();
    assert_eq!(texts, ["a", "b", "c"]);
    assert!(runs[0].font.is_none() && runs[1].font.as_ref().unwrap().bold);
    let red = Some(Color::rgb(0xFF0000));
    assert_eq!(runs[2].font.as_ref().unwrap().color, red);
    assert_eq!(p.notes[0].1.text, "Look here");
    assert_eq!(p.notes[0].1.author.as_deref(), Some("Ann"));
    // A link to a file on that computer is left out.
    assert_eq!(p.links.len(), 1);
    assert_eq!(p.links[0].1.tooltip.as_deref(), Some("Tip"));

    let (book, sheet) = painted(&p);
    let head = book.style_at(sheet, CellRef::new(0, 0));
    assert!(head.bold && head.wrap);
    assert_eq!(
        (head.h_align, head.v_align),
        (HAlign::Center, VAlign::Center)
    );
    assert_eq!(head.fill, Some(Color::rgb(0x4472C4)));
    assert_eq!(head.font_family.unwrap().name(), "Arial");
    assert_eq!(head.font_size.unwrap().points(), 14.);
    assert_eq!(head.borders.bottom.unwrap().style, BorderStyle::Medium);
    let left = head.borders.left.unwrap();
    assert_eq!((left.style, left.color), (BorderStyle::Dashed, red));
    // The merged cells' own left border is not between them.
    let second = book.style_at(sheet, CellRef::new(0, 1));
    assert!(second.borders.left.is_none() && second.borders.bottom.is_some());
    assert_eq!(book.merges(sheet).len(), 1);
    assert_eq!(code(&book, sheet, 1, 0), "\"$\"#,##0.00");
    assert_eq!(code(&book, sheet, 1, 1), "m/d/yyyy");
    // The parent's format, and the book's own font is the new book's.
    assert_eq!(code(&book, sheet, 1, 2), "0%");
    let percent = book.style_at(sheet, CellRef::new(1, 2));
    assert_eq!(percent.underline, Underline::Single);
    assert_eq!((percent.font_family, percent.font_size), (None, None));
    assert_eq!(code(&book, sheet, 0, 3), "@");
    assert!(book.style_at(sheet, CellRef::new(2, 2)).is_default());
    // 120 points are 160 pixels.
    assert!((p.col_widths[1].1.unwrap().chars - 22.14).abs() < 0.01);
    assert!(p.col_widths[0].1.is_none());
}

/// As Excel writes HTML, on both systems.
const HTML: &str = r##"<html xmlns:v="urn:schemas-microsoft-com:vml"
xmlns:o="urn:schemas-microsoft-com:office:office"
xmlns:x="urn:schemas-microsoft-com:office:excel"
xmlns="http://www.w3.org/TR/REC-html40">
<head>
<meta http-equiv=Content-Type content="text/html; charset=utf-8">
<meta name=ProgId content=Excel.Sheet>
<!--[if !mso]><style>v\:* {behavior:url(#default#VML);}</style><![endif]-->
<style>
<!--table
	{mso-displayed-decimal-separator:"\.";
	mso-displayed-thousand-separator:"\,";}
@page
	{margin:.75in .7in .75in .7in;}
.font5
	{color:red;font-size:11.0pt;font-weight:700;font-style:normal;text-decoration:none;
	font-family:Calibri, sans-serif;}
tr
	{mso-height-source:auto;}
td
	{padding-top:1px;color:black;font-size:11.0pt;font-weight:400;font-style:normal;
	text-decoration:none;font-family:Calibri, sans-serif;mso-number-format:General;
	text-align:general;vertical-align:bottom;border:none;mso-pattern:auto;
	white-space:nowrap;mso-rotate:0;}
.xl65
	{color:white;font-size:14.0pt;font-weight:700;font-family:Arial, sans-serif;
	text-align:center;vertical-align:middle;border:.5pt solid windowtext;
	background:#4472C4;mso-pattern:black none;white-space:normal;}
.xl66
	{mso-number-format:"\0022$\0022\#\,\#\#0\.00";}
.xl67
	{mso-number-format:"Short Date";border-top:1.0pt solid red;border-right:1.5pt double windowtext;}
.xl68
	{mso-number-format:"\@";}
.xl69
	{mso-number-format:"_\(\0022$\0022* \#\,\#\#0\.00_\)\;_\(\0022$\0022* \\\(\#\,\#\#0\.00\\\)\;_\(\0022$\0022* \0022-\0022??_\)\;_\(\@_\)";}
.xl70
	{text-align:left;padding-left:18px;mso-char-indent-count:2;mso-rotate:45;}
-->
</style>
</head>
<body link="#0563C1" vlink="#954F72">
<table border=0 cellpadding=0 cellspacing=0 width=300 style='border-collapse:collapse;width:225pt'>
<!--StartFragment-->
 <col width=64 style='width:48pt'>
 <col width=99 span=2 style='mso-width-source:userset;mso-width-alt:3000;width:74pt'>
 <tr height=20 style='height:15.0pt'>
  <td colspan=2 height=20 class=xl65 width=163 style='height:15.0pt;width:122pt'>Total
  &amp; tax</td>
  <td class=xl68 width=99 style='width:74pt'>00123</td>
 </tr>
 <tr height=20 style='height:15.0pt'>
  <td height=20 class=xl66 align=right style='height:15.0pt'>$1,234.57</td>
  <td class=xl67 align=right>1/31/2026</td>
  <td class=xl69><span style='mso-spacerun:yes'> </span>$<span
  style='mso-spacerun:yes'>        </span>-<span style='mso-spacerun:yes'>   </span></td>
 </tr>
 <tr height=20>
  <td class=xl70>a <font class="font5">b</font></td>
  <td colspan=2 style='mso-ignore:colspan'>runs over the next</td>
 </tr>
 <tr height=20>
  <td align=right>42</td>
  <td>one<br>
    two</td>
  <td></td>
 </tr>
<![if supportMisalignedColumns]>
 <tr height=0 style='display:none'><td width=64 style='width:48pt'>x</td></tr>
<![endif]>
<!--EndFragment-->
</table>
</body>
</html>"##;

#[test]
fn excels_html_brings_what_is_shown_and_how() {
    let p = from_html(HTML).unwrap();
    assert_eq!((p.range.rows(), p.range.cols()), (4, 3));
    let typed = |r, c| input(&p.cells, &p, r, c);
    assert_eq!(typed(0, 0), "Total & tax");
    assert_eq!(typed(0, 2), "'00123");
    assert_eq!(typed(1, 0), "$1,234.57");
    assert_eq!(typed(1, 1), "1/31/2026");
    // An accounting zero.
    assert_eq!(typed(1, 2), "0");
    assert_eq!(typed(2, 0), "a b");
    assert_eq!(typed(3, 0), "42");
    assert_eq!(typed(3, 1), "one\ntwo");
    let runs = &p.rich[0].1.runs;
    assert_eq!(runs[1].text, "b");
    assert!(runs[1].font.as_ref().unwrap().bold);

    let (book, sheet) = painted(&p);
    let head = book.style_at(sheet, CellRef::new(0, 0));
    assert!(head.bold && head.wrap);
    assert_eq!(head.fill, Some(Color::rgb(0x4472C4)));
    assert_eq!(head.font_color, Some(Color::rgb(0xFFFFFF)));
    assert_eq!(head.font_family.unwrap().name(), "Arial");
    assert_eq!(
        (head.h_align, head.v_align),
        (HAlign::Center, VAlign::Center)
    );
    assert_eq!(head.borders.top, Some(Border::thin()));
    // One of the two spans is a merged cell, the other text running over.
    assert_eq!(book.merges(sheet).len(), 1);
    assert_eq!(code(&book, sheet, 1, 0), "\"$\"#,##0.00");
    assert_eq!(code(&book, sheet, 1, 1), "m/d/yyyy");
    assert_eq!(
        code(&book, sheet, 1, 2),
        "_(\"$\"* #,##0.00_);_(\"$\"* \\(#,##0.00\\);_(\"$\"* \"-\"??_);_(@_)"
    );
    let date = book.style_at(sheet, CellRef::new(1, 1));
    let top = date.borders.top.unwrap();
    assert_eq!(top.style, BorderStyle::Medium);
    assert_eq!(top.color, Some(Color::rgb(0xFF0000)));
    assert_eq!(date.borders.right.unwrap().style, BorderStyle::Double);
    // The book's own font is not a look.
    assert_eq!((date.font_family, date.font_size), (None, None));
    let turned = book.style_at(sheet, CellRef::new(2, 0));
    assert_eq!((turned.indent, turned.rotation), (2, Rotation::Degrees(45)));
    assert!(book.style_at(sheet, CellRef::new(3, 0)).is_default());
    assert!(book.style_at(sheet, CellRef::new(3, 1)).wrap);
    assert_eq!(p.col_widths.len(), 3);
    assert!((p.col_widths[0].1.unwrap().chars - 8.43).abs() < 0.01);
}

#[test]
fn a_pages_table_is_cells_with_its_look() {
    let html = r##"<html><body><!--StartFragment--><h2>Prices</h2>
    <table style="color: rgb(0, 0, 0); background-color: rgb(255, 255, 255);"><thead>
    <tr><th>Item<th style="background-color: rgb(255, 235, 156)">Price</tr></thead>
    <tbody><tr><td rowspan="2">Tea &euro;<td align=right>12.5%
    <tr><td><b>3</b><p>four</p></td>
    <tr><td><a href="https://example.com/x">here</a></td><td><a href="javascript:x()">no</a></td></tr>
    </table>after<!--EndFragment--></body></html>"##;
    let p = from_html(html).unwrap();
    let typed = |r, c| input(&p.cells, &p, r, c);
    assert_eq!((p.range.rows(), p.range.cols()), (6, 2));
    assert_eq!(
        (typed(0, 0), typed(5, 0)),
        ("Prices".into(), "after".into())
    );
    assert_eq!((typed(1, 0), typed(1, 1)), ("Item".into(), "Price".into()));
    assert_eq!((typed(2, 0), typed(2, 1)), ("Tea €".into(), "12.5%".into()));
    assert_eq!((typed(3, 0), typed(3, 1)), ("".into(), "3\nfour".into()));
    assert_eq!(p.links.len(), 1);
    let (book, sheet) = painted(&p);
    let style = |r, c| book.style_at(sheet, CellRef::new(r, c));
    assert!(style(1, 0).bold && style(1, 0).h_align == HAlign::Center);
    assert_eq!(style(1, 0).fill, None);
    assert_eq!(style(1, 1).fill, Some(Color::rgb(0xFFEB9C)));
    assert_eq!(style(2, 1).h_align, HAlign::Right);
    // What it is typed as keeps its format.
    assert_eq!(code(&book, sheet, 2, 1), "0.00%");
    assert_eq!(style(4, 0).underline, Underline::Single);
    assert_eq!(book.merges(sheet).len(), 1);
}

#[test]
fn text_without_a_table_is_not_cells() {
    assert!(from_html("<p>some <b>bold</b> text</p>").is_none());
    assert!(from_html("").is_none());
    assert!(from_xml("").is_none());
    assert!(from_xml("<Workbook/>").is_none());
    assert!(from_xml("<a><b></a>").is_none());
}

/// Nothing a page can put on the clipboard is more than nonsense: cut
/// short anywhere, or of absurd sizes.
#[test]
fn hostile_input_is_read_without_harm() {
    for text in [XML, HTML] {
        for (i, _) in text.char_indices().step_by(41) {
            let _ = (
                from_xml(&text[..i]),
                from_html(&text[..i]),
                from_html(&text[i..]),
            );
        }
    }
    let deep = "<table><tr><td>".repeat(3000) + "x";
    from_html(&deep).unwrap();
    let p = from_html(
        "<table><tr><td colspan=4294967295 rowspan=4294967295 style='border:1px solid red'>x\
         <td>y<tr><td>z</table>",
    )
    .unwrap();
    assert_eq!((p.range.rows(), p.range.cols()), (MAX_ROWS, MAX_COLS));
    let spans = "<Cell Index='4294967295' MergeAcross='4294967295'><Data>x</Data></Cell>\
        <Cell Index='0' MergeDown='4294967295' MergeAcross='99999'><Data>y</Data></Cell>\
        <Cell Index='1' MergeDown='2'/>";
    let xml = format!(
        "<Workbook><Styles/><Worksheet><Table ExpandedRowCount='4294967295' \
         ExpandedColumnCount='-1'><Column Index='4294967295' Span='4294967295' Width='NaN'/>\
         <Row Index='4294967295' Span='4294967295'>{spans}</Row><Row Index='3'>{spans}</Row>\
         </Table></Worksheet></Workbook>"
    );
    let p = from_xml(&xml).unwrap();
    assert!(p.merges.len() <= 1, "{:?}", p.merges);
    for odd in [
        "<",
        "<a",
        "<a =",
        "<a b='",
        "&#99999999999;",
        "&#x0;",
        "<table><tr><td>&",
        "</",
        "<é",
    ] {
        from_html(odd);
        from_html(&format!("<table><tr><td>{odd}"));
    }
}

/// A big copy: two hundred thousand cells of a few looks.
#[test]
fn many_cells_make_few_blocks() {
    let mut xml = String::from(
        "<Workbook><Styles><Style ss:ID='a'><Font ss:Bold='1'/></Style></Styles><Worksheet>\
         <Table ss:ExpandedColumnCount='10' ss:ExpandedRowCount='20000'>",
    );
    for row in 0..20_000 {
        xml.push_str("<Row>");
        for col in 0..10 {
            let style = if col < 3 { " ss:StyleID='a'" } else { "" };
            xml.push_str(&format!(
                "<Cell{style} ss:Formula='=ROW()'><Data ss:Type='Number'>{row}</Data></Cell>"
            ));
        }
        xml.push_str("</Row>");
    }
    xml.push_str("</Table></Worksheet></Workbook>");
    let p = from_xml(&xml.replace("<Workbook>", "<Workbook xmlns:ss='s'>")).unwrap();
    assert_eq!(p.cells.len(), 200_000);
    let (book, sheet) = painted(&p);
    assert!(book.style_layers(sheet).len() < 5);
    assert!(book.style_at(sheet, CellRef::new(19_999, 2)).bold);
}
