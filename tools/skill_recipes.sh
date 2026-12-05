#!/usr/bin/env bash
# Runs the skill's recipes against a throwaway configuration directory.
#
# The tables are generated from the schema, but a recipe is prose: a renamed
# key or a changed default only shows up when the commands it spells are run.
# Each recipe ends with `norte service config validate`, which fails on an
# unknown key, a wrong type or an out-of-range value.
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
export HOME="$work"
export XDG_CONFIG_HOME="$work/.config"
unset XDG_STATE_HOME XDG_DATA_HOME NORTE_CODE_DATABASE NORTE_CODE_PLUGINS || true
mkdir -p "$XDG_CONFIG_HOME/norte-code"

norte() {
  "$root/target/debug/norte" "$@" >/dev/null
}

# The first write creates the file from the bundled default.
norte service config set 'agents.0.tools.auto_turn_on_job_end=false'
norte service config validate

# 2. Make an agent read-only.
norte service config set 'agents.0.tools.disabled=["write","edit","shell"]'
norte service config validate

# 3. Enable the sandbox.
norte service config set 'agents.0.tools.confinement.sandbox.enabled=true'
norte service config set 'agents.0.tools.confinement.sandbox.writable=["/tmp"]'
norte service config validate

# 4. Add an MCP server.
norte service config set 'agents.0.mcpServers.docs.command=npx'
norte service config set 'agents.0.mcpServers.docs.args=["-y","@acme/docs-mcp"]'
norte service config validate

# 5. Change the default model: one call, because the pair is validated together.
norte service config set 'agents.0.default_provider="subq"' 'agents.0.default_model="subq-savant-latest"'
norte service config validate

# 8. Allow plugin-injected messages for one plugin.
norte service config set 'agents.0.plugins.browser.allow_user_messages=true'
norte service config validate

# A key the service does not read is refused.
if norte service config set 'agents.0.tools.not_a_key=true' 2>/dev/null; then
  echo "a key the service does not read was accepted" >&2
  exit 1
fi

# A value out of range is refused.
if norte service config set 'agents.0.tools.shell_limits.max_timeout_ms=0' 2>/dev/null; then
  echo "an out-of-range value was accepted" >&2
  exit 1
fi

# A half of the provider/model pair is refused.
norte service config set 'agents.0.default_provider=null' 'agents.0.default_model=null'
if norte service config set 'agents.0.default_provider="subq"' 2>/dev/null; then
  echo "half a provider/model pair was accepted" >&2
  exit 1
fi

# The file is unchanged by the refused writes.
norte service config validate
echo "recipes ok"
