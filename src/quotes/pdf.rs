//! A small, dependency-free PDF writer for quotes and signing records (kanban t_6adfc57b Card 4,
//! kanban t_f606caf8 Card 5).
//!
//! The app carries no PDF crate, so this writes a plain PDF 1.4 file by hand: Helvetica /
//! Helvetica-Bold text lines, one or more letter-size pages, an accurate xref table. Every quote
//! line is the same text the console and the customer page show — the numbers come from the SAME
//! stored cents columns (subtotal, discount, tax rate, tax, total), never re-added here. The
//! content stream is uncompressed so a reader (and the proof) can find every figure as text.
//!
//! Card 5 added [`render_lines`]: any page set of lines can be drawn, plus a DRAWN signature as
//! vector polylines (the signing page sends the strokes; nothing is rasterised). A signed quote is
//! the quote's own lines followed by the signing record in ONE file.

/// One drawable line: text, size, bold flag, indent from the left margin.
pub struct Line {
    pub text: String,
    pub size: f32,
    pub bold: bool,
    pub indent: f32,
}

pub struct QuotePdfItem {
    pub name: String,
    pub description: Option<String>,
    pub quantity: String,
    pub unit_price: String,
    pub line_total: String,
}

pub struct QuotePdf {
    pub business_name: String,
    pub quote_number: String,
    pub version: i32,
    pub status: String,
    pub customer_name: String,
    pub customer_email: Option<String>,
    pub issued_at: String,
    pub expires_at: String,
    pub items: Vec<QuotePdfItem>,
    pub subtotal: String,
    pub discount: String,
    pub tax_rate: String,
    pub tax: String,
    pub total: String,
    pub notes: Option<String>,
    pub terms: Option<String>,
    pub footer: String,
}

/// Make text safe for a PDF string literal (WinAnsi / ASCII subset).
fn clean(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '(' => out.push_str("\\("),
            ')' => out.push_str("\\)"),
            '\r' => {}
            '\n' | '\t' => out.push(' '),
            c if (c as u32) >= 32 && (c as u32) < 127 => out.push(c),
            // The handful of typographic characters a quote is likely to hold.
            '\u{2019}' => out.push('\''),
            '\u{2018}' => out.push('\''),
            '\u{201C}' | '\u{201D}' => out.push('"'),
            '\u{2013}' | '\u{2014}' => out.push('-'),
            '\u{2026}' => out.push_str("..."),
            _ => out.push('?'),
        }
    }
    out
}

/// Cost: max characters that fit at a given font size across the usable width (pt).
fn wrap(text: &str, size: f32, max_chars: usize) -> Vec<String> {
    let _ = size;
    let mut lines = Vec::new();
    for raw in text.split('\n') {
        let raw = raw.trim_end();
        if raw.is_empty() {
            lines.push(String::new());
            continue;
        }
        let mut cur = String::new();
        for word in raw.split_whitespace() {
            if cur.is_empty() {
                cur.push_str(word);
            } else if cur.chars().count() + 1 + word.chars().count() <= max_chars {
                cur.push(' ');
                cur.push_str(word);
            } else {
                lines.push(std::mem::take(&mut cur));
                cur.push_str(word);
            }
        }
        if !cur.is_empty() {
            lines.push(cur);
        }
    }
    lines
}

pub fn push_line(lines: &mut Vec<Line>, text: String, size: f32, bold: bool, indent: f32) {
    lines.push(Line {
        text,
        size,
        bold,
        indent,
    });
}

pub fn push_para(lines: &mut Vec<Line>, prefix: Option<&str>, text: &str, size: f32) {
    let max = ((612.0 - 80.0) / (size * 0.52)).floor() as usize;
    let max = max.max(30);
    let wrapped = wrap(text, size, max);
    for (i, l) in wrapped.into_iter().enumerate() {
        let t = if i == 0 {
            match prefix {
                Some(p) => format!("{}{}", p, l),
                None => l,
            }
        } else {
            l
        };
        push_line(lines, t, size, false, 0.0);
    }
}

/// A blank spacer line at the given size.
pub fn push_blank(lines: &mut Vec<Line>, size: f32) {
    lines.push(Line {
        text: String::new(),
        size,
        bold: false,
        indent: 0.0,
    });
}

/// The lines of a quote (one stored version).
pub fn quote_lines(q: &QuotePdf) -> Vec<Line> {
    let mut lines: Vec<Line> = Vec::new();
    let accent_bar = format!("{}", q.business_name);
    push_line(&mut lines, accent_bar, 18.0, true, 0.0);
    push_line(
        &mut lines,
        format!(
            "Quote {}  -  version {}{}",
            q.quote_number,
            q.version,
            if q.status.eq_ignore_ascii_case("draft") {
                " (DRAFT)"
            } else {
                ""
            }
        ),
        13.0,
        true,
        0.0,
    );
    push_blank(&mut lines, 6.0);
    push_line(
        &mut lines,
        format!("Prepared for: {}", q.customer_name),
        10.0,
        false,
        0.0,
    );
    if let Some(e) = q.customer_email.as_deref().filter(|s| !s.is_empty()) {
        push_line(&mut lines, format!("Email: {}", e), 10.0, false, 0.0);
    }
    push_line(
        &mut lines,
        format!("Issued: {}", q.issued_at),
        10.0,
        false,
        0.0,
    );
    push_line(
        &mut lines,
        format!("Valid until: {}", q.expires_at),
        10.0,
        false,
        0.0,
    );
    push_blank(&mut lines, 6.0);

    if q.items.is_empty() {
        push_line(
            &mut lines,
            "No line items on this quote.".to_string(),
            10.0,
            false,
            0.0,
        );
    }
    for (i, it) in q.items.iter().enumerate() {
        let prefix = format!("{}. ", i + 1);
        push_line(
            &mut lines,
            format!("{}{}", prefix, it.name.trim()),
            10.0,
            true,
            0.0,
        );
        if let Some(d) = it
            .description
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            push_para(&mut lines, None, &format!("   {}", d), 9.0);
        }
        push_line(
            &mut lines,
            format!("   {} x {} = {}", it.quantity, it.unit_price, it.line_total),
            9.0,
            false,
            0.0,
        );
    }
    push_blank(&mut lines, 6.0);
    push_line(
        &mut lines,
        format!("Subtotal: {}", q.subtotal),
        10.0,
        false,
        0.0,
    );
    push_line(
        &mut lines,
        format!("Discount: -{}", q.discount),
        10.0,
        false,
        0.0,
    );
    push_line(
        &mut lines,
        format!("Tax ({}): {}", q.tax_rate, q.tax),
        10.0,
        false,
        0.0,
    );
    push_line(&mut lines, format!("TOTAL: {}", q.total), 13.0, true, 0.0);
    push_blank(&mut lines, 6.0);
    if let Some(n) = q.notes.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        push_line(&mut lines, "Notes".to_string(), 10.0, true, 0.0);
        push_para(&mut lines, None, n, 9.0);
        push_blank(&mut lines, 5.0);
    }
    if let Some(t) = q.terms.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        push_line(&mut lines, "Terms".to_string(), 10.0, true, 0.0);
        push_para(&mut lines, None, t, 9.0);
        push_blank(&mut lines, 5.0);
    }
    push_line(&mut lines, q.footer.clone(), 8.0, false, 0.0);
    lines
}

/// Render the quote to PDF bytes.
pub fn render(q: &QuotePdf) -> Vec<u8> {
    render_lines(&quote_lines(q), None)
}

/// Render any line set to PDF bytes. `strokes` is an optional DRAWN signature: a list of
/// polylines in normalised 0..1 coordinates (0,0 = top-left of the drawing box), drawn in a box
/// near the bottom of the last page. When the page is too full for the box a fresh page starts.
pub fn render_lines(lines: &[Line], strokes: Option<&[Vec<[f32; 2]>]>) -> Vec<u8> {
    // Lay the lines onto pages: 700pt usable height, 36pt top and bottom margin.
    let top = 756.0_f32;
    let bottom = 54.0_f32;
    let mut pages: Vec<Vec<(f32, f32, f32, bool, String)>> = Vec::new();
    let mut page: Vec<(f32, f32, f32, bool, String)> = Vec::new();
    let mut y = top;
    for l in lines {
        let step = l.size * 1.38 + 2.0;
        if y - step < bottom {
            pages.push(std::mem::take(&mut page));
            y = top;
        }
        let tx = 40.0 + l.indent;
        page.push((tx, y, l.size, l.bold, clean(&l.text)));
        y -= step;
    }
    if !page.is_empty() {
        pages.push(page);
    }
    if pages.is_empty() {
        pages.push(vec![(40.0, top, 10.0, false, "Document".to_string())]);
    }

    // The drawn signature sits in a box near the bottom of the last page.
    let has_strokes = strokes.map(|s| !s.is_empty()).unwrap_or(false);
    if has_strokes {
        let last_y = pages
            .last()
            .and_then(|p| p.last().map(|el| el.1))
            .unwrap_or(bottom);
        if last_y - 30.0 < 190.0 {
            pages.push(Vec::new());
        }
    }

    // Objects: 1 catalog, 2 pages, 3 Helvetica, 4 Helvetica-Bold, then page+content pairs (5,6, ...)
    let mut objects: Vec<Vec<u8>> = Vec::new();
    let first_page_obj = 5usize;
    let mut kids: Vec<String> = Vec::new();
    for i in 0..pages.len() {
        kids.push(format!("{} 0 R", first_page_obj + i * 2));
    }
    objects.push(b"<< /Type /Catalog /Pages 2 0 R >>".to_vec());
    objects.push(
        format!(
            "<< /Type /Pages /Kids [{}] /Count {} >>",
            kids.join(" "),
            pages.len()
        )
        .into_bytes(),
    );
    objects.push(
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>"
            .to_vec(),
    );
    objects.push(
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold /Encoding /WinAnsiEncoding >>"
            .to_vec(),
    );

    let last_index = pages.len() - 1;
    for (pi, page) in pages.iter().enumerate() {
        let mut stream = String::new();
        for (x, y, size, bold, text) in page {
            let font = if *bold { "/F2" } else { "/F1" };
            stream.push_str(&format!(
                "BT {} {:.1} Tf {:.1} {:.1} Td ({}) Tj ET\n",
                font, size, x, y, text
            ));
        }
        if pi == last_index {
            if let Some(stroke_set) = strokes {
                for line in stroke_set {
                    if line.len() < 2 {
                        continue;
                    }
                    stream.push_str("q 0.9 w 0 0 0 RG\n");
                    for (i, pt) in line.iter().enumerate() {
                        let nx = pt[0].clamp(0.0, 1.0);
                        let ny = pt[1].clamp(0.0, 1.0);
                        let px = 45.0 + nx * 240.0;
                        let py = 165.0 - ny * 70.0;
                        stream.push_str(&format!(
                            "{:.1} {:.1} {}\n",
                            px,
                            py,
                            if i == 0 { "m" } else { "l" }
                        ));
                    }
                    stream.push_str("S Q\n");
                }
            }
        }
        let content_obj_num = objects.len() + 2; // this page's content follows the page object
        objects.push(
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 3 0 R /F2 4 0 R >> >> /Contents {} 0 R >>",
                content_obj_num
            )
            .into_bytes(),
        );
        let bytes = stream.into_bytes();
        let mut obj = format!("<< /Length {} >>\nstream\n", bytes.len()).into_bytes();
        obj.extend_from_slice(&bytes);
        obj.extend_from_slice(b"endstream");
        objects.push(obj);
    }

    // Assemble the file and remember each object's byte offset.
    let mut out: Vec<u8> = Vec::new();
    out.extend_from_slice(b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n");
    let mut offsets: Vec<usize> = Vec::with_capacity(objects.len());
    for (i, obj) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
        out.extend_from_slice(obj);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref_at = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n", objects.len() + 1).as_bytes());
    out.extend_from_slice(b"0000000000 65535 f \n");
    for off in &offsets {
        out.extend_from_slice(format!("{:010} 00000 n \n", off).as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{}\n%%EOF\n",
            objects.len() + 1,
            xref_at
        )
        .as_bytes(),
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> QuotePdf {
        QuotePdf {
            business_name: "Acme Movers".into(),
            quote_number: "Q-1001".into(),
            version: 1,
            status: "sent".into(),
            customer_name: "Jane Doe".into(),
            customer_email: Some("jane@example.com".into()),
            issued_at: "2026-12-29".into(),
            expires_at: "2027-01-12".into(),
            items: vec![QuotePdfItem {
                name: "Two movers".into(),
                description: Some("3 hours".into()),
                quantity: "3".into(),
                unit_price: "$120.00".into(),
                line_total: "$360.00".into(),
            }],
            subtotal: "$360.00".into(),
            discount: "$36.00".into(),
            tax_rate: "8.25%".into(),
            tax: "$26.73".into(),
            total: "$350.73".into(),
            notes: Some("Thanks".into()),
            terms: Some("Net 14".into()),
            footer: "Quote Q-1001".into(),
        }
    }

    #[test]
    fn pdf_carries_every_total_as_text() {
        let bytes = render(&sample());
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.starts_with("%PDF-1.4"));
        assert!(text.trim_end().ends_with("%%EOF"));
        assert!(text.contains("$360.00"));
        assert!(text.contains("$36.00"));
        assert!(text.contains("8.25%"));
        assert!(text.contains("$26.73"));
        assert!(text.contains("$350.73"));
    }

    #[test]
    fn a_drawn_signature_becomes_vector_paths() {
        let mut lines = quote_lines(&sample());
        push_blank(&mut lines, 6.0);
        push_line(
            &mut lines,
            "Signed by: Jane Doe".to_string(),
            10.0,
            false,
            0.0,
        );
        let strokes = vec![vec![[0.1_f32, 0.5_f32], [0.4, 0.2], [0.7, 0.8]]];
        let bytes = render_lines(&lines, Some(&strokes));
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.contains("Signed by: Jane Doe"));
        // 45 + 0.1*240 = 69.0, 165 - 0.5*70 = 130.0
        assert!(text.contains("69.0 130.0 m"));
        assert!(text.contains("S Q"));
    }
}
