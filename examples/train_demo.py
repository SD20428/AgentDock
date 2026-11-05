"""Toy "training" loop that reports progress as AgentDock training JSONL.

Usage (from an AgentDock session with mode "Training JSONL"):
    py examples/train_demo.py --epochs 50 --delay 0.2
Options:
    --fail-at N     raise an error at epoch N (reports training.failed, exit 1)
    --log FILE      also append the JSONL records to FILE (for "JSONL 파일 추적")
No third-party packages are needed. Lines that are not JSON (plain logs) are
ignored by the adapter.
"""
import argparse
import json
import math
import random
import sys
import time


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--epochs", type=int, default=50)
    ap.add_argument("--steps", type=int, default=0, help="steps per epoch (0 = epoch granularity only)")
    ap.add_argument("--delay", type=float, default=0.2)
    ap.add_argument("--fail-at", type=int, default=0)
    ap.add_argument("--log", default="")
    a = ap.parse_args()

    log = open(a.log, "a", encoding="utf-8") if a.log else None

    def emit(rec):
        line = json.dumps(rec)
        print(line, flush=True)
        if log:
            log.write(line + "\n")
            log.flush()

    random.seed(1)
    print("loading dataset ... (plain log line)", flush=True)
    emit({"type": "training.started", "total_epochs": a.epochs, "model": "toy-mlp"})
    total_steps = a.epochs * a.steps if a.steps else None
    for epoch in range(1, a.epochs + 1):
        if a.fail_at and epoch == a.fail_at:
            emit({"type": "training.failed", "epoch": epoch, "total_epochs": a.epochs, "error": "CUDA out of memory (simulated)"})
            print("Traceback (most recent call last): RuntimeError: simulated failure", file=sys.stderr, flush=True)
            return 1
        loss = 2.0 * math.exp(-epoch / (a.epochs / 4)) + random.uniform(0, 0.03)
        acc = min(0.99, 1 - loss / 2.2)
        rec = {
            "type": "training.progress",
            "epoch": epoch,
            "total_epochs": a.epochs,
            "loss": round(loss, 5),
            "val_loss": round(loss * 1.1, 5),
            "accuracy": round(acc, 4),
        }
        if total_steps:
            rec.update(step=epoch * a.steps, total_steps=total_steps)
        emit(rec)
        time.sleep(a.delay)
    emit({"type": "training.completed", "epoch": a.epochs, "total_epochs": a.epochs})
    return 0


if __name__ == "__main__":
    sys.exit(main())
