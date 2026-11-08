#!/usr/bin/env python3
"""Conservative publication preflight. Prints locations, never matched secrets.

This is a small heuristic check, not a replacement for a dedicated secret scanner
or manual review. --history covers blobs reachable from local refs, not the remote
host's caches, deleted refs, release assets, or uncommitted ignored files.
"""
import argparse
import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
RULES = {
    'private-key': re.compile(rb'-----BEGIN (?:RSA |EC |OPENSSH |DSA )?PRIVATE KEY-----[\r\n]+[A-Za-z0-9+/=\r\n]{64,}'),
    'github-token': re.compile(rb'\bgh[pousr]_[A-Za-z0-9]{36,}\b'),
    'github-fine-grained': re.compile(rb'\bgithub_pat_[A-Za-z0-9_]{70,}\b'),
    'aws-access-key': re.compile(rb'\b(?:AKIA|ASIA)[A-Z0-9]{16}\b'),
    'provider-key': re.compile(rb'\bsk-(?:proj-|ant-api\d+-)?[A-Za-z0-9_-]{40,}\b'),
    'credential-url': re.compile(rb'https?://[^\s/:@]+:[^\s/@]{8,}@'),
}


def git(*args):
    return subprocess.check_output(['git', '-C', str(ROOT), *args])


def scan(label, data):
    count = 0
    for rule, pattern in RULES.items():
        for match in pattern.finditer(data):
            line = data[:match.start()].count(b'\n') + 1
            print(f'REVIEW {label}:{line} [{rule}] (value redacted)')
            count += 1
    return count


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--history', action='store_true')
    args = parser.parse_args()
    findings = 0
    checked = 0
    if args.history:
        objects = git('rev-list', '--objects', '--all').splitlines()
        proc = subprocess.Popen(['git', '-C', str(ROOT), 'cat-file', '--batch'],
                                stdin=subprocess.PIPE, stdout=subprocess.PIPE)
        try:
            for entry in objects:
                oid, _, name = entry.partition(b' ')
                proc.stdin.write(oid + b'\n')
                proc.stdin.flush()
                header = proc.stdout.readline().split()
                if len(header) != 3:
                    raise RuntimeError('Cannot read Git object')
                size = int(header[2])
                data = proc.stdout.read(size)
                if len(data) != size or proc.stdout.read(1) != b'\n':
                    raise RuntimeError('Incomplete Git object')
                if header[1] == b'blob':
                    checked += 1
                    findings += scan(f'{oid.decode()[:12]}:{name.decode(errors="replace")}', data)
        finally:
            proc.stdin.close()
            proc.stdout.close()
            proc.wait()
        if proc.returncode:
            raise RuntimeError('git cat-file failed')
    else:
        names = git('ls-files', '--cached', '--others', '--exclude-standard', '-z').split(b'\0')
        for name in sorted(set(names)):
            if not name:
                continue
            relative = name.decode()
            path = ROOT / relative
            if path.is_symlink() or not path.is_file():
                continue
            checked += 1
            findings += scan(relative, path.read_bytes())
            if re.search(r'(^|/)(\.aws|\.codex|\.agents)/|(^|/)\.env(?:\.|$)|\.(?:pem|key|p12|pfx|jks|keystore)$', relative):
                if path.name not in ('.env.example', '.env.sample'):
                    print(f'REVIEW {relative} [sensitive-file-path]')
                    findings += 1
    print(f'Checked {checked} files/blobs; {findings} findings requiring review.')
    print('Limited pattern scan only; no claim that the repository is secret-free.')
    return 1 if findings else 0


if __name__ == '__main__':
    raise SystemExit(main())
