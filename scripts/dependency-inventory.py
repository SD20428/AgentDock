#!/usr/bin/env python3
"""Generate an inventory from npm lockfile metadata without installing packages."""
import json
from pathlib import Path

root = Path(__file__).resolve().parents[1]
rows = []
for project in ('desktop', 'mobile'):
    lock = json.loads((root / project / 'package-lock.json').read_text())
    for path, package in sorted(lock['packages'].items()):
        if not path:
            continue
        rows.append({
            'project': project,
            'path': path,
            'name': package.get('name', path.rsplit('node_modules/', 1)[-1]),
            'version': package.get('version', 'UNKNOWN'),
            'license': package.get('license', 'UNKNOWN'),
            'dev': package.get('dev', False),
            'optional': package.get('optional', False),
        })
output = root / 'docs/dependency-inventory.json'
output.write_text(json.dumps({'source': 'npm lockfile metadata; not a legal compliance audit',
                              'packages': rows}, indent=2, ensure_ascii=False) + '\n')
print(f'{len(rows)} entries; {sum(r["license"] == "UNKNOWN" for r in rows)} missing license metadata')
