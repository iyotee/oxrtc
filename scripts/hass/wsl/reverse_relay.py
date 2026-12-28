"""A reverse TCP relay, so a program in WSL2 reaches a server on Windows that the Windows firewall does not let it dial.

Windows Defender's inbound rules are bound to a program's path, and a WSL2 distribution is on another network: a server
started from a lane's build folder cannot be dialled from WSL2 (the connection times out), while Windows can always dial
the distribution. So the connection is made the other way round, with no change to the firewall:

    python3 reverse_relay.py front 127.0.0.1:<front> 0.0.0.0:<back>       in WSL2: Home Assistant dials <front>
    python  reverse_relay.py agent <wsl address>:<back> 127.0.0.1:<target>   on Windows: dials <back> and the target

The agent keeps a few idle connections to `<back>`; when Home Assistant dials `<front>` the front end hands it to an idle one and
the agent, on the first byte, opens the target and copies both ways. Only for HTTP-shaped traffic (the client speaks first).
Standard library only; it carries bytes and logs no content.
"""

from __future__ import annotations

import asyncio
import sys

POOL = 6


def parse(text: str) -> tuple[str, int]:
    host, port = text.rsplit(":", 1)
    return host, int(port)


async def pipe(reader: asyncio.StreamReader, writer: asyncio.StreamWriter) -> None:
    try:
        while data := await reader.read(65536):
            writer.write(data)
            await writer.drain()
    except (ConnectionError, OSError):
        pass
    finally:
        try:
            writer.close()
        except OSError:
            pass


async def front(front_addr: str, back_addr: str) -> None:
    idle: asyncio.Queue = asyncio.Queue()

    async def on_back(reader: asyncio.StreamReader, writer: asyncio.StreamWriter) -> None:
        await idle.put((reader, writer))

    async def on_front(reader: asyncio.StreamReader, writer: asyncio.StreamWriter) -> None:
        try:
            while True:
                back_reader, back_writer = await asyncio.wait_for(idle.get(), 10)
                if not back_writer.is_closing():
                    break
        except asyncio.TimeoutError:
            writer.close()
            return
        await asyncio.gather(pipe(reader, back_writer), pipe(back_reader, writer))

    fh, fp = parse(front_addr)
    bh, bp = parse(back_addr)
    servers = [await asyncio.start_server(on_front, fh, fp), await asyncio.start_server(on_back, bh, bp)]
    print("front ready", flush=True)
    await asyncio.gather(*(s.serve_forever() for s in servers))


async def agent(back_addr: str, target_addr: str) -> None:
    bh, bp = parse(back_addr)
    th, tp = parse(target_addr)
    idle = 0

    async def one() -> None:
        nonlocal idle
        counted = True
        try:
            reader, writer = await asyncio.open_connection(bh, bp)
            first = await reader.read(65536)
            idle -= 1
            counted = False
            if not first:
                writer.close()
                return
            target_reader, target_writer = await asyncio.open_connection(th, tp)
            target_writer.write(first)
            await asyncio.gather(pipe(reader, target_writer), pipe(target_reader, writer))
        except OSError:
            await asyncio.sleep(1)
        finally:
            if counted:
                idle -= 1

    while True:
        while idle < POOL:
            idle += 1
            asyncio.get_running_loop().create_task(one())
        await asyncio.sleep(0.2)


def main() -> None:
    mode, first, second = sys.argv[1:4]
    asyncio.run(front(first, second) if mode == "front" else agent(first, second))


if __name__ == "__main__":
    main()
