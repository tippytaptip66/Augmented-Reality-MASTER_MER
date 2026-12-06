use ar_core::{ArResult, sha256_hex};
use ar_database::{Database, experiences::AnalyticsSummary};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClientTelemetry {
    pub os_family: &'static str,
    pub browser_family: &'static str,
    pub device_type: &'static str,
}

/// Hash visitor IP with deployment secret salt so zero raw PII IP addresses are persisted.
pub fn hash_visitor_ip(salt: &str, raw_ip: &str) -> String {
    sha256_hex(format!("{salt}:{raw_ip}").as_bytes())
}

pub fn classify_user_agent(ua: &str) -> ClientTelemetry {
    let lower = ua.to_ascii_lowercase();
    let os_family = if lower.contains("iphone") || lower.contains("ipad") || lower.contains("ios") {
        "iOS"
    } else if lower.contains("oculus") || lower.contains("quest") {
        "Meta Horizon OS"
    } else if lower.contains("android") {
        "Android"
    } else if lower.contains("mac os") || lower.contains("macintosh") {
        "macOS"
    } else if lower.contains("windows") {
        "Windows"
    } else if lower.contains("linux") {
        "Linux"
    } else {
        "Unknown"
    };

    let browser_family = if lower.contains("edg/") {
        "Edge"
    } else if lower.contains("chrome") || lower.contains("crios") {
        "Chrome"
    } else if lower.contains("firefox") || lower.contains("fxios") {
        "Firefox"
    } else if lower.contains("safari") {
        "Safari"
    } else {
        "Other"
    };

    let device_type =
        if lower.contains("oculus") || lower.contains("quest") || lower.contains("visionos") {
            "headset"
        } else if lower.contains("ipad") || lower.contains("tablet") {
            "tablet"
        } else if lower.contains("mobile") || lower.contains("iphone") || lower.contains("android")
        {
            "mobile"
        } else {
            "desktop"
        };

    ClientTelemetry {
        os_family,
        browser_family,
        device_type,
    }
}

pub fn sanitize_referrer_domain(referrer: Option<&str>) -> String {
    let Some(r) = referrer else {
        return String::new();
    };
    let trimmed = r.trim();
    let without_scheme = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))
        .unwrap_or(trimmed);
    without_scheme
        .split('/')
        .next()
        .unwrap_or("")
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '-' || *c == ':')
        .take(128)
        .collect()
}

/// Export analytics summary to CSV format.
pub fn export_summary_csv(summary: &AnalyticsSummary) -> String {
    let mut out = String::from("section,label,count\n");
    out.push_str(&format!("totals,total_scans,{}\n", summary.total_scans));
    out.push_str(&format!(
        "totals,total_ar_launches,{}\n",
        summary.total_ar_launches
    ));
    for d in &summary.daily_series {
        out.push_str(&format!("daily,{},{}\n", d.date, d.count));
    }
    for o in &summary.os_breakdown {
        out.push_str(&format!("os,{},{}\n", o.label, o.count));
    }
    for b in &summary.browser_breakdown {
        out.push_str(&format!("browser,{},{}\n", b.label, b.count));
    }
    out
}

/// Render sanitized HTML snippets for configured retargeting pixels (only strict alphanumeric pixel IDs allowed).
pub fn render_retargeting_tags(config: &serde_json::Value) -> String {
    let mut html = String::new();
    if let Some(meta_id) = config.get("meta_pixel_id").and_then(|v| v.as_str())
        && is_safe_pixel_id(meta_id)
    {
        html.push_str(&format!(
            "<!-- Meta Pixel {meta_id} configured --><script>window.__AR_RETARGET_META='{meta_id}';</script>\n"
        ));
    }
    if let Some(gtag_id) = config.get("google_tag_id").and_then(|v| v.as_str())
        && is_safe_pixel_id(gtag_id)
    {
        html.push_str(&format!(
            "<!-- Google Tag {gtag_id} configured --><script>window.__AR_RETARGET_GTAG='{gtag_id}';</script>\n"
        ));
    }
    if let Some(li_id) = config.get("linkedin_partner_id").and_then(|v| v.as_str())
        && is_safe_pixel_id(li_id)
    {
        html.push_str(&format!(
            "<!-- LinkedIn Tag {li_id} configured --><script>window.__AR_RETARGET_LINKEDIN='{li_id}';</script>\n"
        ));
    }
    html
}

fn is_safe_pixel_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 40
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

pub async fn record_scan(
    db: &Database,
    salt: &str,
    experience_id: &str,
    qr_code_id: Option<&str>,
    event_type: &str,
    user_agent: &str,
    raw_ip: &str,
    referrer: Option<&str>,
) -> ArResult<()> {
    let tel = classify_user_agent(user_agent);
    let ip_hash = hash_visitor_ip(salt, raw_ip);
    let ref_dom = sanitize_referrer_domain(referrer);
    db.record_analytics_event(
        experience_id,
        qr_code_id,
        event_type,
        tel.os_family,
        tel.browser_family,
        tel.device_type,
        "ZZ",
        &ip_hash,
        &ref_dom,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ua_classification_and_ip_privacy() {
        let ios = classify_user_agent(
            "Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15 Mobile Safari/604.1",
        );
        assert_eq!(ios.os_family, "iOS");
        assert_eq!(ios.browser_family, "Safari");
        assert_eq!(ios.device_type, "mobile");

        let hash = hash_visitor_ip("salt", "192.0.2.10");
        assert_ne!(hash, "192.0.2.10");
        assert_eq!(hash.len(), 64);

        // XSS payload in pixel ID must be rejected
        let safe = render_retargeting_tags(&serde_json::json!({
            "meta_pixel_id": "<script>evil()</script>",
            "google_tag_id": "G-12345ABC"
        }));
        assert!(!safe.contains("evil"));
        assert!(safe.contains("G-12345ABC"));
    }
}
