"""MediaMTX with its HLS source connected all the time (`sourceOnDemand: no`): the second MediaMTX row of an
HLS-origin scenario (hls_keys.py), whose first viewer does not pay the source's start."""

from __future__ import annotations

from servers.mediamtx import Mediamtx


class MediamtxAlways(Mediamtx):
    name = "mediamtx_always"
    binary_name = "mediamtx"
    hls_only = True
    layouts = frozenset({"plain"})

    def paths(self, wants: set[str]) -> dict[str, dict]:
        paths = super().paths(wants)
        for path in paths.values():
            if path.get("sourceOnDemand"):
                path["sourceOnDemand"] = False
        return paths


ADAPTER = MediamtxAlways
