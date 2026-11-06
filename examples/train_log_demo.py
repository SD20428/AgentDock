"""Toy training loop that writes a CSV log or a TensorBoard event log.

Usage (AgentDock session, mode "학습 — CSV 로그" / "학습 — TensorBoard"):
    py examples/train_log_demo.py --format csv --log runs/train.csv --epochs 20
    py examples/train_log_demo.py --format tensorboard --log runs/tb --epochs 20
Options:
    --delay S       seconds per epoch (default 0.2)
    --fail-at N     exit with code 1 at epoch N (no structured failure record:
                    CSV/TensorBoard logs cannot express one, the exit code does)

No third-party packages are needed: the TensorBoard writer below produces the
same TFRecord/protobuf framing as torch.utils.tensorboard.SummaryWriter
(scalar `simple_value` summaries) so AgentDock can be tried without PyTorch.
"""
import argparse
import math
import os
import random
import socket
import struct
import sys
import time

# ---- minimal TensorBoard event writer -------------------------------------

_CRC_TABLE = []
for _i in range(256):
    _c = _i
    for _ in range(8):
        _c = (0x82F63B78 ^ (_c >> 1)) if _c & 1 else _c >> 1
    _CRC_TABLE.append(_c)


def _crc32c(data: bytes) -> int:
    c = 0xFFFFFFFF
    for b in data:
        c = _CRC_TABLE[(c ^ b) & 0xFF] ^ (c >> 8)
    return c ^ 0xFFFFFFFF


def _masked(data: bytes) -> int:
    c = _crc32c(data)
    return ((((c >> 15) | (c << 17)) & 0xFFFFFFFF) + 0xA282EAD8) & 0xFFFFFFFF


def _varint(v: int) -> bytes:
    out = bytearray()
    while v >= 0x80:
        out.append((v & 0x7F) | 0x80)
        v >>= 7
    out.append(v)
    return bytes(out)


def _bytes_field(n: int, b: bytes) -> bytes:
    return _varint(n << 3 | 2) + _varint(len(b)) + b


class EventWriter:
    def __init__(self, logdir: str):
        os.makedirs(logdir, exist_ok=True)
        name = f"events.out.tfevents.{int(time.time())}.{socket.gethostname()}.agentdock-demo"
        self.f = open(os.path.join(logdir, name), "ab")
        self._write(_varint(1 << 3 | 1) + struct.pack("<d", time.time()) + _bytes_field(3, b"brain.Event:2"))

    def _write(self, event: bytes):
        header = struct.pack("<Q", len(event))
        self.f.write(header + struct.pack("<I", _masked(header)) + event + struct.pack("<I", _masked(event)))
        self.f.flush()

    def scalars(self, step: int, values: dict):
        summary = b"".join(
            _bytes_field(1, _bytes_field(1, tag.encode()) + _varint(2 << 3 | 5) + struct.pack("<f", v))
            for tag, v in values.items()
        )
        self._write(_varint(1 << 3 | 1) + struct.pack("<d", time.time()) + _varint(2 << 3) + _varint(step) + _bytes_field(5, summary))


# ---- training loop ----------------------------------------------------------


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--format", choices=["csv", "tensorboard"], required=True)
    ap.add_argument("--log", required=True, help="CSV file, or TensorBoard log directory")
    ap.add_argument("--epochs", type=int, default=20)
    ap.add_argument("--delay", type=float, default=0.2)
    ap.add_argument("--fail-at", type=int, default=0)
    a = ap.parse_args()

    random.seed(1)
    if a.format == "csv":
        os.makedirs(os.path.dirname(os.path.abspath(a.log)), exist_ok=True)
        new = not os.path.exists(a.log) or os.path.getsize(a.log) == 0
        csv = open(a.log, "a", encoding="utf-8")
        if new:
            csv.write("epoch,total_epochs,train_loss,val_loss,train_acc,lr\n")
            csv.flush()
        tb = None
    else:
        csv = None
        tb = EventWriter(a.log)

    print(f"training toy model for {a.epochs} epochs ({a.format} log: {a.log})", flush=True)
    for epoch in range(1, a.epochs + 1):
        if a.fail_at and epoch == a.fail_at:
            print("RuntimeError: simulated failure", file=sys.stderr, flush=True)
            return 1
        loss = 2.0 * math.exp(-epoch / (a.epochs / 4)) + random.uniform(0, 0.03)
        acc = min(0.99, 1 - loss / 2.2)
        lr = 0.001 * (0.95 ** epoch)
        if csv:
            csv.write(f"{epoch},{a.epochs},{loss:.5f},{loss * 1.1:.5f},{acc:.4f},{lr:.6f}\n")
            csv.flush()
        else:
            tb.scalars(epoch, {"Loss/train": loss, "Loss/val": loss * 1.1, "Accuracy/train": acc, "epoch": float(epoch)})
        print(f"epoch {epoch}/{a.epochs} loss={loss:.4f} acc={acc:.3f}", flush=True)
        time.sleep(a.delay)
    print("done", flush=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
