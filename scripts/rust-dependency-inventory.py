#!/usr/bin/env python3
"""Inventory locked Rust packages using local crate metadata; requires Python 3.11+."""
import json
import os
from pathlib import Path
import tomllib

root = Path(__file__).resolve().parents[1]
cargo_home = Path(os.environ.get('CARGO_HOME', Path.home() / '.cargo'))
registries = sorted((cargo_home / 'registry/src').glob('*'))
lock = tomllib.loads((root / 'desktop/src-tauri/Cargo.lock').read_text())
rows = []
for package in lock['package']:
    if 'source' not in package:
        continue
    metadata = {}
    for registry in registries:
        manifest = registry / f"{package['name']}-{package['version']}" / 'Cargo.toml'
        if manifest.is_file():
            metadata = tomllib.loads(manifest.read_text()).get('package', {})
            break
    rows.append({'name': package['name'], 'version': package['version'],
                 'license': metadata.get('license', 'UNKNOWN'),
                 'license_file': metadata.get('license-file')})
(root / 'docs/rust-dependency-inventory.json').write_text(json.dumps({
    'source': 'Cargo.lock and locally cached crate metadata; UNKNOWN requires review',
    'packages': rows}, indent=2) + '\n')
print(f'{len(rows)} entries; {sum(x["license"] == "UNKNOWN" for x in rows)} missing license metadata')
