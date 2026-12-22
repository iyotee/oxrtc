"""Diffs a result against a golden and applies the differences a case explains.

Both are the JSON `runner.run_case` returns. A difference is `(where, golden, actual)` with `where` a dotted path
(`validate.accepted`, `names.cam1.conf_name`, `actions.3.alive.r1`). A case lists the differences oxrtc is expected to
have in `differs: [{where, decision, why}]`; a `where` matches a difference when it is that path or a parent of it.
Everything not explained is a failure: the rig never says "close enough".
"""

from __future__ import annotations

#: Keys of a golden that describe the recording, not the behaviour.
META = ("schema", "server", "id", "facts", "note", "file")


def diff(golden, actual, where: str = "") -> list[tuple[str, object, object]]:
    if isinstance(golden, dict) and isinstance(actual, dict):
        out = []
        for key in sorted(set(golden) | set(actual)):
            if not where and key in META:
                continue
            path = f"{where}.{key}" if where else str(key)
            if key not in golden:
                out.append((path, "<absent>", actual[key]))
            elif key not in actual:
                out.append((path, golden[key], "<absent>"))
            else:
                out.extend(diff(golden[key], actual[key], path))
        return out
    if isinstance(golden, list) and isinstance(actual, list):
        out = []
        for i in range(max(len(golden), len(actual))):
            path = f"{where}.{i}"
            if i >= len(golden):
                out.append((path, "<absent>", actual[i]))
            elif i >= len(actual):
                out.append((path, golden[i], "<absent>"))
            else:
                out.extend(diff(golden[i], actual[i], path))
        return out
    return [] if golden == actual else [(where, golden, actual)]


def covers(where: str, path: str) -> bool:
    return path == where or path.startswith(where + ".")


def classify(differences, differs: list[dict]):
    """Splits differences into (explained, unexplained) by the case's `differs`; also returns unused entries."""
    explained, unexplained, used = [], [], set()
    for d in differences:
        for i, entry in enumerate(differs):
            if covers(entry["where"], d[0]):
                explained.append((d, entry))
                used.add(i)
                break
        else:
            unexplained.append(d)
    unused = [e for i, e in enumerate(differs) if i not in used]
    return explained, unexplained, unused
