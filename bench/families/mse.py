"""M01: MSE through go2rtc's player over /api/ws (families/players.py)."""

from families import players


def drive(run, server, record) -> None:
    players.play_cases(run, server, record, "mse")
