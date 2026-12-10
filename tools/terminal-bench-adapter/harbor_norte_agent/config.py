"""Synthetic Norte configuration written by the adapter.

Nothing here is read from the host's ``~/.config/norte-code``: the benchmark
runs a Norte agent with a known, minimal profile, and the provider catalogue is
a parameter so a future model only needs a new entry.
"""

import json
from dataclasses import dataclass, field
from typing import Any

CONFIG_VERSION = 1

SHELL_TOOL = "shell"

DEFAULT_PROVIDERS: dict[str, dict[str, Any]] = {
    "subq": {
        "name": "SubQ",
        "doc": "https://docs.subq.ai",
        "environment_keys": ["SUBQ_API_KEY"],
        "wires": [
            {
                "api": "https://api.subq.ai/v1",
                "schema": "openai",
                "auth": "bearer",
            }
        ],
    },
}

DEFAULT_MODELS: list[dict[str, Any]] = [
    {
        "id": "subq-savant-latest",
        "provider_id": "subq",
        "name": "SubQ Savant Latest",
        "modalities": {"input": ["text", "image"], "output": ["text"]},
        "supported_params": ["tools"],
        "limit": {"context": 4000000, "output": None},
        "status": "beta",
        "reasoning": {
            "mandatory": True,
            "default_enabled": True,
            "default_effort": "high",
            "supported_efforts": ["low", "high", "max"],
        },
    },
]

AGENT_NAME = "norte"


def _agent_document() -> dict[str, Any]:
    """One agent with the ``shell`` tool and no model or provider of its own.

    The model and provider are a separate layer: the run's ``--provider`` and
    ``--model`` pick them from the catalogue, so the profile stays empty and the
    same agent is reused for every model the benchmark is run with.
    """
    return {
        "version": CONFIG_VERSION,
        "default_agent": AGENT_NAME,
        "agents": [
            {
                "version": CONFIG_VERSION,
                "name": AGENT_NAME,
                "description": "Terminal-Bench agent: one prompt, the shell tool.",
                "default_provider": None,
                "default_model": None,
                "delegates": [],
                "tools": {"enabled": [SHELL_TOOL], "disabled": []},
                "skills": {"enabled": False},
                "mcpServers": {},
                "reasoning": {"default": "auto"},
                "approvals": {"allow": [], "deny": []},
                "compaction": {"enabled": True, "threshold": 0.9, "trigger": "idle", "keep_recent": 6},
                "retry": {"max_attempts": 5, "backoff_ms": 5000, "max_delay_ms": 60000},
                "delegation": {
                    "max_depth": 1,
                    "max_concurrent": 1,
                    "max_held_messages": 20,
                    "child_idle_ttl_s": 172800,
                },
                "max_iterations": None,
                "extensions": {},
                "cost": {"show": True},            }
        ],
    }


@dataclass(frozen=True)
class SyntheticConfig:
    """The files the adapter uploads, as JSON-ready documents."""

    providers: dict[str, Any] = field(default_factory=lambda: {"providers": DEFAULT_PROVIDERS})
    models: dict[str, Any] = field(default_factory=lambda: {"models": DEFAULT_MODELS})
    agent: dict[str, Any] = field(default_factory=_agent_document)

    def files(self) -> dict[str, str]:
        """Map of remote file name to its JSON body."""
        return {
            "providers.json": json.dumps(self.providers, indent=2, sort_keys=True),
            "models.json": json.dumps(self.models, indent=2, sort_keys=True),
            "service.json": json.dumps(self.agent, indent=2, sort_keys=True),
        }
