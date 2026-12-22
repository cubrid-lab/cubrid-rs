#!/usr/bin/env python3
"""Record one CAS session for the replay tests.

    record_proxy.py LISTEN_PORT BROKER_PORT OUTPUT_FILE

Forwards one client connection to a broker on 127.0.0.1 and writes what crossed
it, one line per run of bytes in one direction: ``C <hex>`` (client) or
``S <hex>`` (server). Use a disposable database with synthetic data only: the
file holds the database name, the user, the password field and every row.
"""
import select
import socket
import sys


def main() -> int:
    listen_port, broker_port, output = int(sys.argv[1]), int(sys.argv[2]), sys.argv[3]
    server = socket.create_server(("127.0.0.1", listen_port))
    print(f"listening on {listen_port}", flush=True)
    client, _ = server.accept()
    broker = socket.create_connection(("127.0.0.1", broker_port))
    peers = {client: (broker, "C"), broker: (client, "S")}
    chunks: list[tuple[str, bytearray]] = []
    while True:
        readable, _, _ = select.select(list(peers), [], [], 30)
        if not readable:
            print("idle timeout", file=sys.stderr)
            return 1
        for sock in readable:
            data = sock.recv(65536)
            other, side = peers[sock]
            if not data:
                with open(output, "w", encoding="ascii") as out:
                    out.writelines(f"{s} {b.hex()}\n" for s, b in chunks)
                return 0
            if chunks and chunks[-1][0] == side:
                chunks[-1][1].extend(data)
            else:
                chunks.append((side, bytearray(data)))
            other.sendall(data)


if __name__ == "__main__":
    sys.exit(main())
