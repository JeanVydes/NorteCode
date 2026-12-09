"""Harbor installed-agent adapter that runs the Norte CLI headless."""

import json
import shlex
from pathlib import Path
from typing import ClassVar, override

from pydantic import Field

from harbor.agents.capabilities import AgentCapabilities
from harbor.agents.installed.base import BaseInstalledAgent, with_prompt_template
from harbor.agents.options import InstalledAgentOptions
from harbor.environments.base import BaseEnvironment
from harbor.models.agent.context import AgentContext

from harbor_norte_agent.config import SyntheticConfig
from harbor_norte_agent.transcript import parse_transcript

_REMOTE_BIN_DIR = "$HOME/.local/bin"
_REMOTE_BINARY_PATH = f"{_REMOTE_BIN_DIR}/norte"
_REMOTE_CONFIG_DIR = "$HOME/.config/norte-code"
_STAGING_BINARY = "/tmp/norte-agent-binary"
_STAGING_CONFIG_DIR = "/tmp/norte-agent-config"
_STAGING_SECRETS = "/tmp/norte-agent-secrets.json"
_TRANSCRIPT_FILE = "norte.txt"


class NorteOptions(InstalledAgentOptions):
    """Adapter options, passed by Harbor as ``--ak key=value``."""

    binary: str | None = Field(
        default=None,
        description=(
            "Host path to a Norte binary to upload. When unset, Norte is "
            "installed inside the container with `cargo install`."
        ),
    )
    repo: str = Field(
        default="https://github.com/JeanVydes/NorteCode",
        description="Repository cargo installs Norte from when binary is unset.",
    )
    repo_branch: str | None = Field(
        default="main",
        description=(
            "Branch of repo to install from. Set to null to build the "
            "repository's default branch, without --branch."
        ),
    )
    install_timeout_sec: int = Field(
        default=3600,
        gt=0,
        description="How long the in-container cargo install may take.",
    )
    working_dir: str = Field(
        default="/app",
        description="Directory in the container where Norte runs.",
    )
    timeout_sec: int = Field(
        default=1800,
        gt=0,
        description="Maximum silence between events, passed to --timeout.",
    )
    agent: str | None = Field(
        default="norte",
        description="Value for --agent; the synthetic service.json declares `norte`.",
    )
    provider: str | None = Field(default=None, description="Value for --provider.")
    model: str | None = Field(
        default=None,
        description="Value for --model; falls back to the model Harbor passes with -m.",
    )
    thinking: str | None = Field(default=None, description="Value for --thinking.")
    session_persists: bool = Field(
        default=False,
        description="Keep the session on disk (--persists).",
    )


class NorteAgent(BaseInstalledAgent):
    """Runs ``norte -p "<prompt>"`` inside the task container.

    The container gets a synthetic configuration (see
    :mod:`harbor_norte_agent.config`), never the host's: one agent with the
    ``shell`` tool, a provider catalogue holding SubQ, and no default model or
    provider. Credentials arrive only through ``extra_env``, so the caller
    decides what the run can see.
    """

    capabilities = AgentCapabilities()
    options_model: ClassVar[type[InstalledAgentOptions] | None] = NorteOptions

    @staticmethod
    @override
    def name() -> str:
        return "norte"

    @override
    def get_version_command(self) -> str | None:
        return f'"{_REMOTE_BINARY_PATH}" --version'

    @override
    def parse_version(self, stdout: str) -> str:
        for line in stdout.splitlines():
            if line.strip():
                return line.strip()
        return stdout.strip()

    @override
    def version(self) -> str | None:
        return self._version

    @override
    async def install(self, environment: BaseEnvironment) -> None:
        await self.ensure_system_dependencies(
            environment,
            ("bash", "curl", "git", "coreutils", "build_tools", "ca_certificates"),
        )
        await self.exec_as_agent(environment, command=f'mkdir -p "{_REMOTE_BIN_DIR}"')
        if self._options().binary is not None:
            return
        # Nothing comes from the host: when the image has no Rust toolchain the
        # adapter installs one, then builds Norte from its repository.
        await self.exec_as_agent(
            environment,
            command=(
                'if ! command -v cargo >/dev/null 2>&1; then '
                'curl --proto "=https" --tlsv1.2 -sSf https://sh.rustup.rs '
                '| sh -s -- -y --profile minimal; fi'
            ),
            timeout_sec=self._options().install_timeout_sec,
        )
        options = self._options()
        branch = (
            f"--branch {shlex.quote(options.repo_branch)} "
            if options.repo_branch
            else ""
        )
        await self.exec_as_agent(
            environment,
            command=(
                '. "$HOME/.cargo/env"; '
                f'cargo install --git {shlex.quote(options.repo)} '
                f"{branch}norte-code-cli "
                f'--root "$HOME/.local" --force'
            ),
            timeout_sec=options.install_timeout_sec,
        )

    @override
    async def configure(self, environment: BaseEnvironment) -> None:
        # upload_file takes a literal container path, so files land in a
        # staging directory and are moved into place by a shell that expands
        # $HOME.
        await self.exec_as_agent(
            environment,
            command=(
                f'mkdir -p "{_REMOTE_BIN_DIR}" "{_REMOTE_CONFIG_DIR}" '
                f"{_STAGING_CONFIG_DIR}"
            ),
        )
        if (binary := self._options().binary) is not None:
            await self._upload_binary(environment, Path(binary).expanduser())
        for name, body in SyntheticConfig().files().items():
            await self._upload_config_text(
                environment,
                content=body,
                remote_path=f"{_STAGING_CONFIG_DIR}/{name}",
                filename=name,
            )
        await self.exec_as_agent(
            environment,
            command=(
                f'mv {_STAGING_CONFIG_DIR}/*.json "{_REMOTE_CONFIG_DIR}/" && '
                f"rmdir {_STAGING_CONFIG_DIR}"
            ),
        )
        # The service reads provider keys from its environment or from
        # secrets.json; the daemon does not reliably inherit an exec-only env,
        # so the keys the caller passed are written beside the config (0600).
        secrets = self._secrets_document()
        if secrets:
            await self._upload_config_text(
                environment,
                content=secrets,
                remote_path=_STAGING_SECRETS,
                filename="secrets.json",
            )
            await self.exec_as_agent(
                environment,
                command=(
                    f'mv {_STAGING_SECRETS} "{_REMOTE_CONFIG_DIR}/secrets.json" && '
                    f'chmod 600 "{_REMOTE_CONFIG_DIR}/secrets.json"'
                ),
            )
        # The prompt CLI talks to the local service, so it must be running.
        await self.exec_as_agent(
            environment,
            command=f'export PATH="{_REMOTE_BIN_DIR}:$PATH"; norte service up',
        )

    @override
    @with_prompt_template
    async def run(
        self,
        instruction: str,
        environment: BaseEnvironment,
        context: AgentContext,
    ) -> None:
        options = self._options()
        await self.exec_as_agent(
            environment,
            command=self._build_run_command(instruction, options),
            env=dict(self._extra_env) or None,
            timeout_sec=None,
        )

    def _secrets_document(self) -> str:
        """Provider keys from the caller's explicit env, as secrets.json.

        Norte names the key by provider id (``subq``) and falls back to the
        variable its catalogue entry declares (``SUBQ_API_KEY``), so both
        spellings of a passed variable are written.
        """
        entries: dict[str, str] = {}
        for provider, entry in SyntheticConfig().providers["providers"].items():
            for variable in entry.get("environment_keys", []):
                value = self._extra_env.get(variable)
                if value:
                    entries[provider] = value
                    entries[variable] = value
        return json.dumps(entries, indent=2, sort_keys=True) if entries else ""

    async def _upload_binary(self, environment: BaseEnvironment, binary: Path) -> None:
        if not binary.is_file():
            raise FileNotFoundError(
                f"Norte binary not found at {binary}. Leave `binary` unset to "
                "install Norte inside the container, or point `--ak binary=<path>` "
                "at a compiled binary."
            )
        await environment.upload_file(binary, _STAGING_BINARY)
        await self.exec_as_agent(
            environment,
            command=(
                f'mv "{_STAGING_BINARY}" "{_REMOTE_BINARY_PATH}" && '
                f'chmod 0755 "{_REMOTE_BINARY_PATH}"'
            ),
        )

    def _build_run_command(self, instruction: str, options: NorteOptions) -> str:
        logs_dir = shlex.quote(self.environment_logs_dir.as_posix())
        command = [
            "norte",
            "-p",
            shlex.quote(instruction),
            "--transcript",
            "--timeout",
            str(options.timeout_sec),
        ]
        if options.agent:
            command += ["--agent", shlex.quote(options.agent)]
        if options.provider:
            command += ["--provider", shlex.quote(options.provider)]
        model = options.model or self.model_name
        if model:
            command += ["--model", shlex.quote(model)]
        if options.thinking:
            command += ["--thinking", shlex.quote(options.thinking)]
        if options.session_persists:
            command.append("--persists")

        return (
            f'export PATH="{_REMOTE_BIN_DIR}:$PATH"; '
            f"mkdir -p {logs_dir}; "
            f"cd {shlex.quote(options.working_dir)} && "
            f"{' '.join(command)} 2>&1 | tee {logs_dir}/{_TRANSCRIPT_FILE}"
        )

    @override
    def populate_context_post_run(self, context: AgentContext) -> None:
        transcript_path = self.logs_dir / _TRANSCRIPT_FILE
        if not transcript_path.is_file():
            self.logger.debug("Norte transcript not found: %s", transcript_path)
            return
        text = transcript_path.read_text(encoding="utf-8", errors="replace")
        try:
            trajectory = parse_transcript(
                text,
                agent_version=self.version() or "unknown",
                model_name=self.model_name,
            )
        except Exception:
            # The CLI's own output is the only witness of why it failed, and
            # this hook runs after the container is gone: keep it visible.
            self.logger.warning("Could not parse Norte transcript: %s", text.strip()[:2000])
            return
        context.metadata = {
            **(context.metadata or {}),
            "trajectory": trajectory.to_json_dict(),
        }

    def _options(self) -> NorteOptions:
        options = self.options
        if not isinstance(options, NorteOptions):
            raise ValueError("NorteAgent requires its NorteOptions to be resolved")
        return options
