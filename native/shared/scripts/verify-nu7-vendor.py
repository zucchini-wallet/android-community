"""Verify the NU7 backport; no network or wallet secrets required."""
import hashlib
import json
from pathlib import Path

root = Path(__file__).resolve().parent.parent
record = json.loads((root / 'vendor/nu7/provenance.json').read_text())
vendor = root / 'vendor/nu7/zcash_protocol'
actual = {str(p.relative_to(vendor)) for p in vendor.rglob('*') if p.is_file()}
assert actual == set(record['files']), 'Vendored crate file inventory changed'
for name, expected in record['files'].items():
    content = (vendor / name).read_bytes()
    if name == 'src/consensus.rs':
        source = content.decode()
        assert source.count('0x7719_0ad9 => Ok(BranchId::Nu7)') == 1
        assert source.count('BranchId::Nu7 => 0x7719_0ad9') == 1
        assert source.count('NetworkUpgrade::Nu7 => Some(BlockHeight(4_465_026))') == 1
        assert source.count('NetworkUpgrade::Nu7 => Some(BlockHeight(3_543_405))') == 1
        source = source.replace('0x7719_0ad9 => Ok(BranchId::Nu7)', '0xffff_ffff => Ok(BranchId::Nu7)')
        source = source.replace('BranchId::Nu7 => 0x7719_0ad9', 'BranchId::Nu7 => 0xffff_ffff')
        source = source.replace('NetworkUpgrade::Nu7 => Some(BlockHeight(4_465_026))', 'NetworkUpgrade::Nu7 => None')
        source = source.replace('NetworkUpgrade::Nu7 => Some(BlockHeight(3_543_405))', 'NetworkUpgrade::Nu7 => None')
        content = source.encode()
    assert hashlib.sha256(content).hexdigest() == expected, f'Unexpected vendored change: {name}'
print('Verified published zcash_protocol 0.10.6 with only the four documented NU7 substitutions')

backend_record = json.loads((root / 'vendor/nu7/backend-provenance.json').read_text())
backend = root / 'vendor/nu7/zakura-client-backend'
assert set(backend_record['patched_files']) == {
    'src/data_api/anchor_retention.rs',
    'src/data_api/wallet.rs',
    'src/fees/common.rs',
    'src/proposal.rs',
}, 'Unexpected wallet backend patch inventory'
backend_files = backend_record['files'] | backend_record['patched_files']
actual = {str(p.relative_to(backend)) for p in backend.rglob('*') if p.is_file()}
assert actual == set(backend_files), 'Vendored wallet backend file inventory changed'
for name, expected in backend_files.items():
    assert hashlib.sha256((backend / name).read_bytes()).hexdigest() == expected, (
        f'Unexpected vendored wallet backend change: {name}'
    )
print('Verified pinned Zakura client backend rc5 and recorded ZIP 218/318 patches')
