//! Trusted native fixture only. Rebuild the independent cdylib with the
//! same compiler and candidate as the daemon. Hash checks identify the
//! copy being loaded; they do not make untrusted native code safe.
use super::{Result, TITLE, driver, provider, text};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
    fs,
    io::Read,
    path::PathBuf,
    time::Duration,
};
use tokio::{net::TcpListener, time::timeout};

const CASES: [(&str, &str); 2] = [
    ("norte-code", "allowed bookmark"),
    ("run-only", "denied bookmark"),
];

fn profile(id: &str, grants: &[&str]) -> Value {
    json!({"id":id,"name":id,"default_provider":"fixture","default_model":"replayed",
        "max_iterations":4,"retry":{"max_attempts":0},"approvals":{"allow":["bookmark_read"]},
        "plugins":{"public-bookmark":{"capabilities":grants}},
        "tools":{"enabled":["bookmark_read"]}})
}

fn install(home: &driver::Home) -> Result<()> {
    let library = PathBuf::from(
        std::env::var_os("NC_BOOKMARK_FIXTURE").ok_or("missing NC_BOOKMARK_FIXTURE")?,
    );
    let expected = std::env::var("NC_BOOKMARK_SHA256")?;
    assert!(library.is_absolute() && library.symlink_metadata()?.is_file());
    assert_eq!(
        library.file_name().and_then(|s| s.to_str()),
        Some("libpublic_bookmark_fixture.so")
    );
    let dir = home.plugin_dir();
    fs::create_dir_all(&dir)?;
    let copy = dir.join("public-bookmark.so");
    fs::copy(library, &copy)?;
    let mut hash = Sha256::new();
    let mut file = fs::File::open(copy)?;
    let mut buffer = [0u8; 8192];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hash.update(buffer.get(..n).ok_or("invalid read")?);
    }
    let mut actual = String::with_capacity(64);
    for byte in hash.finalize() {
        write!(actual, "{byte:02x}")?;
    }
    assert_eq!(actual, expected);
    Ok(())
}

#[derive(Default)]
struct Witness {
    titles: BTreeSet<String>,
    rounds: BTreeMap<String, u8>,
}

impl Witness {
    fn reply(&mut self, payload: &Value) -> Result<(Value, &'static str)> {
        let messages = payload["messages"].as_array().ok_or("no messages")?;
        let user = text(
            &messages
                .iter()
                .find(|m| m["role"] == "user")
                .ok_or("no user")?["content"],
        )?;
        if messages.iter().any(|m| {
            m["role"] == "system" && text(&m["content"]).is_ok_and(|s| s.trim() == TITLE.trim())
        }) {
            let prompt = user
                .strip_prefix("<first_user_message>\n")
                .and_then(|s| s.strip_suffix("\n</first_user_message>"))
                .ok_or("bad title")?;
            assert!(
                CASES.iter().any(|(_, p)| *p == prompt) && self.titles.insert(prompt.to_owned())
            );
            return Ok((json!({"content":"Bookmarks"}), "stop"));
        }
        let &(profile, _) = CASES
            .iter()
            .find(|(_, p)| *p == user)
            .ok_or("unknown prompt")?;
        let [tool] = payload["tools"]
            .as_array()
            .ok_or("missing tools")?
            .as_slice()
        else {
            return Err("expected exactly one session tool".into());
        };
        assert_eq!(tool["function"]["name"], "bookmark_read");
        assert!(
            tool.pointer("/function/parameters/properties/expected_revision")
                .is_some()
        );
        let round = self.rounds.entry(user.to_owned()).or_default();
        *round = round.checked_add(1).ok_or("round overflow")?;
        let last = messages.last().ok_or("empty history")?;
        if *round == 1 {
            assert_eq!(last["role"], "user");
            return Ok((
                json!({"tool_calls":[{"index":0,"id":"bookmark-call","type":"function",
                "function":{"name":"bookmark_read","arguments":r#"{"expected_revision":0}"#}}]}),
                "tool_calls",
            ));
        }
        assert_eq!(*round, 2);
        assert_eq!(last["role"], "tool");
        assert_eq!(last["tool_call_id"], "bookmark-call");
        let result = last["content"].to_string();
        let allowed = profile == "norte-code";
        assert_eq!(result.contains("bookmark revision=0 absent"), allowed);
        assert_eq!(result.contains("operation not granted"), !allowed);
        Ok((json!({"content":"checked"}), "stop"))
    }
}

#[tokio::test]
#[ignore = "requires independently rebuilt trusted NC_BOOKMARK_FIXTURE and NC_BOOKMARK_SHA256"]
async fn managed_external_bookmark_requires_separate_read_state_grant() -> Result<()> {
    timeout(Duration::from_secs(90), exercise()).await?
}

async fn exercise() -> Result<()> {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let config = json!({"version":1,"default_agent":"norte-code","plugin_composition":{
        "bundled":[],"strategies":{"tool.bookmark_read":"public-bookmark"}},
        "agents":[profile("norte-code",&["run_session_tool","read_state"]),profile("run-only",&["run_session_tool"])]});
    let home = driver::Home::new(listener.local_addr()?, &config)?;
    install(&home)?;
    let mut witness = Witness::default();
    let commands = async {
        let host = home.start().await?;
        let mut sessions = BTreeSet::new();
        for (agent, prompt) in CASES {
            let session = home.prompt(agent, prompt, "checked").await?;
            check_status(&home, &session, agent == "norte-code").await?;
            assert!(sessions.insert(session));
        }
        driver::stop(host).await
    };
    tokio::select! {
        result=provider::serve(&listener,|request|witness.reply(request))=>return result,
        result=commands=>result?,
    }
    assert_eq!(witness.titles.len(), CASES.len());
    for (_, prompt) in CASES {
        assert_eq!(witness.rounds.get(prompt), Some(&2));
    }
    Ok(())
}

// Exercise real discovery and invocation in fresh CLI processes. The profiles
// differ in ReadState; this is not a live revocation test.
async fn check_status(home: &driver::Home, session: &str, allowed: bool) -> Result<()> {
    use std::process::Stdio;
    use tokio::io::AsyncWriteExt;
    let discovery = home
        .command()
        .arg("operations")
        .stdout(Stdio::piped())
        .output()
        .await?;
    assert!(discovery.status.success());
    let descriptors: Vec<raep_types_v2::OperationDescriptor> =
        serde_json::from_slice(&discovery.stdout)?;
    let mut matches = descriptors
        .iter()
        .filter(|op| op.id.name.as_str() == "norte.extension.bookmark-status");
    let operation = matches.next().ok_or("bookmark status was not advertised")?;
    assert!(matches.next().is_none());
    assert_eq!(operation.id.version.as_str(), "1");
    assert_eq!(operation.side_effect, raep_types_v2::SideEffect::ReadOnly);
    let mut child = home
        .command()
        .args([
            "read-operation",
            "--session-id",
            session,
            "--name",
            operation.id.name.as_str(),
            "--version",
            operation.id.version.as_str(),
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    child
        .stdin
        .take()
        .ok_or("missing command input")?
        .write_all(b"{}")
        .await?;
    let result = child.wait_with_output().await?;
    if allowed {
        assert!(
            result.status.success(),
            "CLI read failed: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert_eq!(
            serde_json::from_slice::<Value>(&result.stdout)?,
            json!({"message":"bookmark revision=0 present=false"})
        );
    } else {
        assert!(!result.status.success() && result.stdout.is_empty());
        let failure: Value = serde_json::from_slice(&result.stderr)?;
        assert_eq!(failure["kind"], "operation");
        assert_eq!(failure["message"], "prompt rejected: Standard(Forbidden)");
    }
    Ok(())
}
