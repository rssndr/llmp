use llmp::{Confidence, Finding, FindingKind, Report, Suggestion, SuggestionKind};

pub fn render(report: &Report) -> String {
    let mut lines = Vec::new();
    let span = report
        .window
        .map(|w| {
            format!(
                " over {}",
                duration(w.end_ms.saturating_sub(w.start_ms) as f64)
            )
        })
        .unwrap_or_default();
    lines.push(format!(
        "llmp doctor: {} requests{span}, {} analysed",
        report.coverage.records, report.coverage.analysed
    ));
    if report.suggestions.is_empty() {
        lines.push("no suggestions".into());
    } else {
        lines.push("suggestions (ranked, savings are upper bounds and overlap):".into());
        for suggestion in &report.suggestions {
            lines.push(format!("  {}", suggestion_line(suggestion)));
        }
        if let Some(bound) = llmp::combined_loss_bound(&report.rows, &report.suggestions) {
            let measured = report.time.lost_ms.map(|m| m.value);
            let high = measured.map_or(bound.high.value, |m| bound.high.value.min(m));
            let measured_text = measured
                .map(duration)
                .unwrap_or_else(|| "not measured".into());
            let span = if bound.low.value == high {
                duration(high)
            } else {
                format!("{}–{}", duration(bound.low.value), duration(high))
            };
            lines.push(format!(
                "  combined loss-based bound {span} (measured loss: {measured_text})"
            ));
        }
        let size_kinds = [
            SuggestionKind::RemoveUnusedTool,
            SuggestionKind::ShrinkToolSchema,
            SuggestionKind::ShrinkSystemPrompt,
        ];
        let size_sum: f64 = report
            .suggestions
            .iter()
            .filter(|s| size_kinds.contains(&s.kind))
            .filter_map(|s| s.savings_ms.map(|r| r.high.value))
            .sum();
        if size_sum > 0.0 {
            match report.time.prefill_ms {
                Some(prefill) if prefill.value > 0.0 => lines.push(format!(
                    "  size-based savings total {} of {} prefill ({:.0}%)",
                    duration(size_sum),
                    duration(prefill.value),
                    100.0 * size_sum / prefill.value
                )),
                _ => lines.push(format!(
                    "  size-based savings total {} (prefill not measured)",
                    duration(size_sum)
                )),
            }
        }
    }
    let unserved: Vec<&Finding> = report
        .findings
        .iter()
        .filter(|f| {
            matches!(
                f.kind,
                FindingKind::ServerCacheLoss
                    | FindingKind::OtherConversationEviction
                    | FindingKind::OtherModelEviction
            )
        })
        .collect();
    if !unserved.is_empty() {
        lines.push("server-side findings (no client change suggested):".into());
        for finding in unserved {
            lines.push(format!("  {}", finding_line(finding)));
        }
    }
    let mut text = lines.join("\n");
    text.push('\n');
    text
}

fn suggestion_line(suggestion: &Suggestion) -> String {
    let evidence = &suggestion.evidence;
    let text = |key: &str| {
        evidence
            .get(key)
            .and_then(|v| v.as_str())
            .unwrap_or("?")
            .to_string()
    };
    let number = |key: &str| evidence.get(key).and_then(|v| v.as_u64()).unwrap_or(0);
    let model = suggestion.model.as_deref().unwrap_or("?");
    let client = suggestion
        .client
        .as_deref()
        .map(|c| format!(" [{c}]"))
        .unwrap_or_default();
    let wording = match suggestion.kind {
        SuggestionKind::StabilizePromptTail => format!(
            "stabilize the end of the system prompt on {model}{client}: it changed in {} of {} turns",
            number("breaks"),
            number("links")
        ),
        SuggestionKind::StabilizeSystemPrompt => format!(
            "stabilize the system prompt on {model}{client}: rewritten in {} of {} turns",
            number("broken"),
            number("links")
        ),
        SuggestionKind::VolatilePromptContent => format!(
            "move volatile content (matches {}) out of the system prompt on {model}{client}: {} turns",
            pattern_word(&text("pattern")),
            number("breaks")
        ),
        SuggestionKind::RemoveUnusedTool => format!(
            "remove tool {}{client}: offered on {} requests, never called",
            text("tool"),
            number("offered")
        ),
        SuggestionKind::ShrinkToolSchema => format!(
            "shrink the schema of tool {}{client}: {} tokens, {} over the threshold",
            text("tool"),
            number("schema_tokens"),
            number("schema_tokens").saturating_sub(number("threshold"))
        ),
        SuggestionKind::ShrinkSystemPrompt => format!(
            "shrink the system prompt on {model}{client}: {} tokens, {} over the threshold",
            number("system_tokens"),
            number("system_tokens").saturating_sub(number("threshold"))
        ),
        SuggestionKind::MoveSideCallsOffModel => format!(
            "move side-calls off {model}: {} ran on the conversation model",
            plural(number("side_calls"), "side-call")
        ),
    };
    let saving = match (&suggestion.savings_ms, suggestion.savings_tokens) {
        (Some(range), tokens) => {
            let tokens = tokens
                .map(|t| format!(", {} tokens", thousands(u64::from(t.value))))
                .unwrap_or_default();
            let span = if range.low.value == range.high.value {
                duration(range.high.value)
            } else {
                format!(
                    "{}–{}",
                    duration(range.low.value),
                    duration(range.high.value)
                )
            };
            format!(
                " — est. saving {span}{tokens} ({})",
                source_note(range.high.source)
            )
        }
        (None, Some(tokens)) => format!(
            " — est. saving {} tokens ({})",
            thousands(u64::from(tokens.value)),
            source_note(tokens.source)
        ),
        (None, None) => String::new(),
    };
    format!(
        "[{}] {wording}{saving}",
        confidence_label(suggestion.confidence)
    )
}

fn finding_line(finding: &Finding) -> String {
    let model = finding.model.as_deref().unwrap_or("?");
    let lost = match (finding.lost_tokens, finding.lost_ms) {
        (Some(tokens), ms) => format!(": {} lost", size(u64::from(tokens), ms)),
        (None, _) => ", loss not measured".into(),
    };
    let kind = match finding.kind {
        FindingKind::ServerCacheLoss => "server cache loss",
        FindingKind::OtherConversationEviction => "cache lost to other conversations",
        FindingKind::OtherModelEviction => "cache lost to other models",
        _ => "finding",
    };
    format!(
        "[{}] {kind} on {model} ({} turns){lost}",
        confidence_label(finding.confidence),
        finding.rows.len()
    )
}

fn pattern_word(pattern: &str) -> &str {
    match pattern {
        "iso_date" => "a date",
        "time" => "a time of day",
        "weekday" => "a weekday name",
        "month" => "a month name",
        "today" | "tomorrow" | "yesterday" => "a relative day",
        other => other,
    }
}

fn confidence_label(confidence: Confidence) -> &'static str {
    match confidence {
        Confidence::High => "high",
        Confidence::Medium => "medium",
        Confidence::Low => "low",
    }
}

fn source_note(source: llmp::Source) -> &'static str {
    match source {
        llmp::Source::Server | llmp::Source::Tokenizer => "measured",
        llmp::Source::Proxy => "proxy-timed, upper bound",
        llmp::Source::Estimate => "estimated",
    }
}

fn size(tokens: u64, ms: Option<llmp::Measured<f64>>) -> String {
    match ms {
        Some(ms) => format!("{} ({} tokens)", duration(ms.value), thousands(tokens)),
        None => format!("{} tokens", thousands(tokens)),
    }
}

fn duration(ms: f64) -> String {
    let ms = ms.max(0.0);
    if ms < 1000.0 {
        return format!("{ms:.0} ms");
    }
    let seconds = ms / 1000.0;
    if seconds < 60.0 {
        return format!("{seconds:.1} s");
    }
    let total = seconds.round() as u64;
    let (hours, minutes, seconds) = (total / 3600, total / 60 % 60, total % 60);
    if hours > 0 {
        format!("{hours}h {minutes}m")
    } else {
        format!("{minutes}m {seconds}s")
    }
}

fn thousands(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn plural(n: u64, noun: &str) -> String {
    if n == 1 {
        format!("1 {noun}")
    } else {
        format!("{} {noun}s", thousands(n))
    }
}
