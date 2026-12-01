"""M02: stream.mp4 in a <video> (families/players.py)."""

from families import players


def drive(run, server, record) -> None:
    players.play_cases(run, server, record, "mp4")
