"""Explicit benchmark route inputs, independent of Harbor and the Norte user profile."""
import json
import re
from pathlib import Path


def select_route(providers_file, models_file, provider, model, key, environ):
    if not all((providers_file, models_file, provider, model, key)):
        raise ValueError("provide providers_file, models_file, provider, model and credential_env")
    if not re.fullmatch(r"[A-Z][A-Z0-9_]*", key) or not key.endswith(("_KEY", "_TOKEN", "_SECRET", "_PASSWORD")):
        raise ValueError("credential_env must name a credential variable ending in _KEY, _TOKEN, _SECRET or _PASSWORD")
    def document(path, name):
        path = Path(path)
        if path.name != name:
            raise ValueError(f"expected explicit {name}")
        return json.loads(path.read_text(encoding="utf-8"))
    entry = document(providers_file, "providers.json")["providers"].get(provider)
    if not entry or key not in entry.get("environment_keys", []) or not entry.get("wires"):
        raise ValueError("selected provider must declare the credential variable and at least one wire")
    matches = [item for item in document(models_file, "models.json")["models"]
               if item["provider_id"] == provider and item["id"] == model]
    if len(matches) != 1:
        raise ValueError("catalogue must contain exactly one matching provider/model")
    if not environ.get(key):
        raise ValueError(f"missing credential environment variable: {key}")
    return ({"providers": {provider: {**entry, "environment_keys": [key]}}},
            {"models": matches}, {key: environ[key]})
