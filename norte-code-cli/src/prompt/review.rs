//! Private foreground tool review. Nothing written here goes to the transcript, stdout or a logger.
use norte_code_client::ApprovalReview;
use std::io::IsTerminal;
#[cfg(unix)]
mod pager;

pub(crate) fn available() -> bool {
    cfg!(unix) && std::io::stdin().is_terminal() && std::io::stderr().is_terminal()
}
fn decision(input: &str, id: &str) -> Option<bool> {
    match input.split_whitespace().collect::<Vec<_>>().as_slice() {
        ["allow", exact] if *exact == id => Some(true),
        ["deny", exact] if *exact == id => Some(false),
        _ => None,
    }
}

pub(super) async fn drive(review: Option<ApprovalReview>) -> &'static str {
    let Some(review) = review else {
        return std::future::pending().await;
    };
    #[cfg(unix)]
    {
        interactive(review)
            .await
            .unwrap_or("private tool review closed")
    }
    #[cfg(not(unix))]
    {
        drop(review);
        "interactive tool review is unavailable on this platform"
    }
}

#[cfg(unix)]
async fn interactive(review: ApprovalReview) -> Option<&'static str> {
    use std::fs::OpenOptions;
    use std::io::Read as _;
    use std::os::unix::fs::OpenOptionsExt;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NONBLOCK)
        .open("/dev/tty")
        .ok()?;
    loop {
        let requests = review.pending().await.ok()?;
        let Some(req) = requests.first() else {
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            continue;
        };
        // Exact JSON, visibly escaped, including terminal controls, bidi marks and newlines.
        let mut tty = &file;
        let view = format!(
            "Tool: {}\nRegistered identity: {}\nTurn: {}  Call: {}\nPolicy revision: {}\nResource: {}\nExact arguments (JSON): {}",
            safe(&req.name),
            safe(&req.identity),
            req.turn,
            req.call,
            req.config_revision,
            req.resource_generation
                .as_deref()
                .map_or_else(|| "none".into(), safe),
            safe(&req.arguments.to_string())
        );
        let mut pages = pager::PrivateScreen::open(&file, &view, &req.id).ok()?;
        let mut freshness = tokio::time::Instant::now();
        let mut buf = [0u8; 512];
        loop {
            let n = match tty.read(&mut buf) {
                Ok(n) => n,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    if freshness.elapsed() >= std::time::Duration::from_millis(350) {
                        if !review.pending().await.ok()?.iter().any(|p| p.id == req.id) {
                            break;
                        }
                        pages.refresh().ok()?;
                        freshness = tokio::time::Instant::now();
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(75)).await;
                    continue;
                }
                Err(_) => return None,
            };
            if n == 0 {
                return None;
            }
            // A long or incomplete line is not a decision.
            let line = std::str::from_utf8(buf.get(..n)?).ok()?;
            if !line.ends_with('\n') || line.lines().count() != 1 {
                return Some("invalid decision; no permission granted");
            }
            if let Some(allow) = pages.input(line).ok()? {
                review
                    .decide(&req.id, norte_code_wire::approval::Decision { allow })
                    .await
                    .ok()?;
                break;
            }
        }
    }
}

#[cfg(unix)]
fn safe(text: &str) -> String {
    text.chars()
        .flat_map(|c| {
            if c.is_ascii_graphic() || c == ' ' {
                c.to_string()
            } else {
                c.escape_unicode().to_string()
            }
            .chars()
            .collect::<Vec<_>>()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_explicit_full_id_is_a_decision() {
        for text in ["", "yes", "allow", "deny wrong", "allow required extra"] {
            assert_eq!(super::decision(text, "required"), None);
        }
        assert_eq!(super::decision("deny required\n", "required"), Some(false));
        assert_eq!(super::decision("allow required\n", "required"), Some(true));
    }
}
