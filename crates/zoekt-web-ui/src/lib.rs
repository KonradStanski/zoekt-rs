use zoekt_core::SearchResult;

pub fn render_search_page(query: &str, result: Option<&SearchResult>) -> String {
    let query_escaped = escape_html(query);
    let body = match result {
        Some(result) => render_results(result),
        None => "<p class=\"muted\">Enter a query to search this repo.</p>".to_string(),
    };

    format!(
        r#"<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <title>zoekt-rs demo</title>
  <style>
    :root {{
      --bg: #f7f4ed;
      --panel: #fffdf8;
      --text: #1f1e1a;
      --muted: #6b675d;
      --line: #d9d0bf;
      --accent: #8f3b2e;
      --accent-2: #244f46;
      --code: #f2ece1;
    }}
    * {{ box-sizing: border-box; }}
    body {{
      margin: 0;
      font-family: Georgia, "Iowan Old Style", "Palatino Linotype", serif;
      background:
        radial-gradient(circle at top left, rgba(143, 59, 46, 0.12), transparent 32rem),
        radial-gradient(circle at top right, rgba(36, 79, 70, 0.10), transparent 28rem),
        var(--bg);
      color: var(--text);
    }}
    main {{
      max-width: 72rem;
      margin: 0 auto;
      padding: 2rem 1rem 4rem;
    }}
    .hero {{
      margin-bottom: 1.5rem;
    }}
    .hero h1 {{
      margin: 0 0 0.4rem;
      font-size: clamp(2rem, 4vw, 3.75rem);
      line-height: 0.95;
      letter-spacing: -0.03em;
    }}
    .hero p {{
      margin: 0;
      color: var(--muted);
      font-size: 1rem;
    }}
    form {{
      display: grid;
      grid-template-columns: 1fr auto;
      gap: 0.75rem;
      background: var(--panel);
      padding: 0.9rem;
      border: 1px solid var(--line);
      border-radius: 1rem;
      box-shadow: 0 0.8rem 2rem rgba(31, 30, 26, 0.08);
      margin-bottom: 1rem;
    }}
    input[type="search"] {{
      width: 100%;
      border: 1px solid var(--line);
      border-radius: 0.75rem;
      padding: 0.9rem 1rem;
      font: inherit;
      background: #fff;
      color: var(--text);
    }}
    button {{
      border: 0;
      border-radius: 0.75rem;
      padding: 0.9rem 1.2rem;
      font: inherit;
      font-weight: 700;
      background: var(--accent);
      color: #fffaf5;
      cursor: pointer;
    }}
    .meta {{
      display: flex;
      gap: 1rem;
      flex-wrap: wrap;
      margin-bottom: 1rem;
      color: var(--muted);
      font-size: 0.95rem;
    }}
    .muted {{
      color: var(--muted);
    }}
    .results {{
      display: grid;
      gap: 1rem;
    }}
    .file {{
      background: var(--panel);
      border: 1px solid var(--line);
      border-radius: 1rem;
      padding: 1rem;
    }}
    .file h2 {{
      margin: 0 0 0.3rem;
      font-size: 1.05rem;
      font-family: "SFMono-Regular", Consolas, "Liberation Mono", monospace;
    }}
    .repo {{
      color: var(--accent-2);
      font-size: 0.9rem;
      margin-bottom: 0.85rem;
    }}
    pre {{
      margin: 0;
      overflow: auto;
      padding: 0.85rem;
      background: var(--code);
      border-radius: 0.75rem;
      border: 1px solid rgba(0,0,0,0.04);
      font-size: 0.9rem;
      line-height: 1.5;
    }}
    mark {{
      background: #ffd98f;
      color: inherit;
      padding: 0 0.1rem;
      border-radius: 0.2rem;
    }}
    @media (max-width: 700px) {{
      form {{
        grid-template-columns: 1fr;
      }}
    }}
  </style>
</head>
<body>
  <main>
    <section class="hero">
      <h1>zoekt-rs</h1>
      <p>Demo search UI for the current repository.</p>
    </section>
    <form method="get" action="/">
      <input type="search" name="q" value="{query_escaped}" placeholder="Try: sym:router, file:README, alpha.*beta" autofocus />
      <button type="submit">Search</button>
    </form>
    {body}
  </main>
</body>
</html>"#
    )
}

fn render_results(result: &SearchResult) -> String {
    let meta = format!(
        "<div class=\"meta\"><span>{} file results</span><span>{} candidate docs</span><span>{} files considered</span></div>",
        result.files.len(),
        result.stats.candidate_docs,
        result.stats.files_considered
    );

    if result.files.is_empty() {
        return format!("{meta}<p class=\"muted\">No results.</p>");
    }

    let mut html = String::new();
    html.push_str(&meta);
    html.push_str("<section class=\"results\">");
    for file in &result.files {
        html.push_str("<article class=\"file\">");
        html.push_str(&format!(
            "<h2>{}</h2><div class=\"repo\">{}</div>",
            escape_html(&file.file_name),
            escape_html(&file.repository)
        ));
        for line in &file.line_matches {
            html.push_str("<pre>");
            if line.line_number > 0 {
                html.push_str(&format!("{:>4} ", line.line_number));
            }
            html.push_str(&highlight_line(&line.line, &line.fragments));
            html.push_str("</pre>");
        }
        html.push_str("</article>");
    }
    html.push_str("</section>");
    html
}

fn highlight_line(line: &str, fragments: &[zoekt_core::LineFragmentMatch]) -> String {
    if fragments.is_empty() {
        return escape_html(line);
    }

    let mut out = String::new();
    let mut cursor = 0;
    let mut spans = fragments.to_vec();
    spans.sort_by_key(|fragment| fragment.offset);
    for fragment in spans {
        let start = fragment.offset.min(line.len());
        let end = (fragment.offset + fragment.length).min(line.len());
        if start < cursor || start >= end {
            continue;
        }
        out.push_str(&escape_html(&line[cursor..start]));
        out.push_str("<mark>");
        out.push_str(&escape_html(&line[start..end]));
        out.push_str("</mark>");
        cursor = end;
    }
    out.push_str(&escape_html(&line[cursor..]));
    out
}

fn escape_html(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use zoekt_core::{FileMatch, LineFragmentMatch, LineMatch, SearchResult, Stats};

    use super::render_search_page;

    #[test]
    fn renders_search_result_page() {
        let html = render_search_page(
            "alpha",
            Some(&SearchResult {
                files: vec![FileMatch {
                    file_name: "src/lib.rs".to_string(),
                    repository: "repo".to_string(),
                    language: Some("Rust".to_string()),
                    line_matches: vec![LineMatch {
                        line: "pub fn alpha() {}".to_string(),
                        line_number: 1,
                        line_start: 0,
                        line_end: 17,
                        before: Vec::new(),
                        after: Vec::new(),
                        fragments: vec![LineFragmentMatch {
                            offset: 7,
                            length: 5,
                            symbol: None,
                        }],
                    }],
                    score: 1.0,
                    debug: None,
                }],
                stats: Stats {
                    candidate_docs: 1,
                    files_considered: 1,
                    ..Stats::default()
                },
            }),
        );

        assert!(html.contains("src/lib.rs"));
        assert!(html.contains("<mark>alpha</mark>"));
    }
}
