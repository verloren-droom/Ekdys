"""Assemble the public update metadata from verified client build receipts."""

import json
import re

from scripts.ekdys_tools.client_artifacts import FLUTTER_REVISION, PREVIEW_ASSETS, versioned_client_asset
from scripts.ekdys_tools.validation import unique_fields


NAME = 'latest.json'
BACKUP = 'latest-previous.json'
MAX_METADATA = 65536
CLI_RECEIPT = 'staged-cli-receipt.json'
LINUX_SIGNATURE = 'staged-linux-signature'


def receipt_name(artifact):
    return f'staged-{artifact}.json'


def client_assets(platform, tag):
    name = versioned_client_asset(PREVIEW_ASSETS[platform], tag)
    if platform == 'linux':
        name = name.removesuffix('.tar.gz') + '-preview.tar.gz'
    return name, receipt_name(name)


def package_names(tag, names):
    required = {client_assets(platform, tag)[0] for platform in ('android', 'ios', 'macos', 'windows')}
    linux = {client_assets('linux', tag)[0], versioned_client_asset(PREVIEW_ASSETS['linux'], tag)}
    return (required | (linux & names)) if required <= names and linux & names else set()


def metadata(tag, assets):
    result = {'version': tag[1:], 'flutter_revision': FLUTTER_REVISION,
              'assets': sorted(assets, key=lambda record: (record['platform'], record['artifact']))}
    return (json.dumps(result, indent=2, ensure_ascii=False) + '\n').encode()


def _verified(record, asset):
    digest = record.get('sha256')
    return (asset is not None and asset['state'] == 'uploaded'
            and type(record.get('bytes')) is int and 0 < record['bytes'] <= 128 * 1024**2
            and asset['size'] == record['bytes'] and isinstance(digest, str)
            and re.fullmatch(r'[0-9a-f]{64}', digest) and asset['digest'] == 'sha256:' + digest
            and re.fullmatch(r'[0-9a-f]{40}', record.get('source_revision', '')))


def assemble(tag, assets, read):
    """Return one document and the staging attachments it supersedes."""
    names = {asset['name']: asset for asset in assets}
    wanted = package_names(tag, names.keys())
    if not wanted:
        raise ValueError('Release is missing verified assets for one or more client platforms.')
    old = names.get(NAME) or names.get(BACKUP)
    current = {} if old is None else json.loads(read(old), object_pairs_hook=unique_fields)
    if current and (current.get('version') != tag[1:] or current.get('flutter_revision') != FLUTTER_REVISION):
        raise ValueError('Existing client manifest selects a different version.')
    records = {record['artifact']: record for record in current.get('assets', [])}
    if len(records) != len(current.get('assets', [])):
        raise ValueError('Existing client manifest contains duplicate archives.')
    staged = []
    platforms = {client_assets(platform, tag)[0]: (platform, client_assets(platform, tag)[1])
                 for platform in PREVIEW_ASSETS}
    signed_linux = versioned_client_asset(PREVIEW_ASSETS['linux'], tag)
    platforms[signed_linux] = ('linux', receipt_name(signed_linux))
    for name in sorted(wanted):
        platform, filename = platforms[name]
        if receipt := names.get(filename):
            raw = read(receipt)
            record = json.loads(raw, object_pairs_hook=unique_fields)
            staged.append(receipt)
            if name == signed_linux:
                # The detached signature covers the original receipt bytes.
                signature = names.get(LINUX_SIGNATURE)
                if signature is None or record.get('artifact') != PREVIEW_ASSETS['linux']:
                    raise ValueError('The Linux archive requires its original signed receipt.')
                detached = read(signature)
                if len(detached) != 64:
                    raise ValueError('The Linux signature has an invalid length.')
                record.update(artifact=name, code_signing='ed25519', signed_receipt=raw.decode(),
                              signature=detached.hex())
            if record.get('artifact') != name or record.get('platform', platform) != platform:
                raise ValueError(f'Client receipt selects the wrong archive: {filename}')
            record['platform'] = platform
            records[name] = record
        record = records.get(name)
        if record is None or record.get('platform') != platform or not _verified(record, names[name]):
            raise ValueError(f'Client manifest does not match the verified archive: {name}')
        if name == signed_linux and (signature := names.get(LINUX_SIGNATURE)):
            if read(signature).hex() != record.get('signature'):
                raise ValueError('The Linux signature differs from the verified receipt.')
            staged.append(signature)

    cli_receipt = names.get(CLI_RECEIPT)
    if cli_receipt is not None:
        cli = json.loads(read(cli_receipt), object_pairs_hook=unique_fields)
        if cli['version'] != tag[1:]:
            raise ValueError('CLI build receipt selects a different version.')
        for entry in cli['archives']:
            name = entry['artifact']
            if not re.fullmatch(rf'ekdys-cli-{re.escape(tag[1:])}-[a-z0-9]+-[a-z0-9]+\.tar\.gz', name):
                raise ValueError('CLI build receipt selects an invalid archive.')
            records[name] = {**entry, 'platform': 'cli', 'source_revision': cli['sourceRevision']}
        staged.append(cli_receipt)
    for name, record in records.items():
        if record.get('platform') == 'cli':
            if not _verified(record, names.get(name)):
                raise ValueError(f'CLI manifest does not match the verified archive: {name}')
            wanted.add(name)
    contents = metadata(tag, (records[name] for name in wanted))
    if len(contents) > MAX_METADATA:
        raise ValueError('The public client manifest exceeds its limit.')
    return contents, staged
