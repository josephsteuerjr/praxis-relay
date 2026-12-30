"""Exercise two updater generations on a disposable GitHub Windows runner.

Only the test copies of the *source* updaters see the ephemeral signing key
and the in-process file transport. They are never packaged or cached. The
first payload is the release candidate itself, the second is a version bump.
"""
import base64
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import socket
import subprocess as sp
import tempfile
import time
import zipfile

from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey

ROOT = Path(__file__).resolve().parents[1]
VERSION = json.loads((ROOT / 'desktop/tauri.conf.json').read_text())['version']
major, minor, patch = VERSION.split('.')
NEXT = f'{major}.{minor}.{int(patch) + 1}'
KEY = Ed25519PrivateKey.generate()
PUBLIC = base64.b64encode(KEY.public_key().public_bytes_raw()).decode()
EXE = 'praxis-relay-desktop.exe'
CLI = 'praxis-relay-headless.exe'
CACHE = '.praxis-relay-update.cache'


def wait(test, seconds=90):
    start = time.monotonic()
    while time.monotonic() - start < seconds:
        if test():
            return
        time.sleep(.25)
    raise AssertionError(f'No change after {seconds}s at line {test.__code__.co_firstlineno}')


def port():
    with socket.socket() as sock:
        sock.bind(('127.0.0.1', 0))
        return sock.getsockname()[1]


def instrument_webview(tree):
    # Drive exactly the same IPC as the UI inside the test WebView. The
    # release runtime on Windows Server need not expose a CDP debug port.
    # Neither this controller nor the test key enters any packaged build.
    path = tree/'desktop/src/main.rs'
    rust = path.read_text(encoding='utf-8')
    assert rust.count('tauri::generate_handler![') == 1
    rust = rust.replace('tauri::generate_handler![', 'tauri::generate_handler![qa_stage,')
    rust += r"""
#[tauri::command]
fn qa_stage(result: Option<String>) -> String {
    let feed = std::path::PathBuf::from(std::env::var_os("QA_FEED").unwrap());
    if let Some(value) = result {
        std::fs::write(feed.join("result.tmp"), value).unwrap();
        std::fs::rename(feed.join("result.tmp"), feed.join("result")).unwrap();
    }
    std::fs::read_to_string(feed.join("stage")).unwrap_or_default()
}
"""
    path.write_text(rust, encoding='utf-8')
    with (tree/'desktop/ui/app.js').open('a', encoding='utf-8') as output:
        output.write(r"""
;(async function testUpdate() {
    const ipc = window.__TAURI__.core.invoke;
    const stage = value => ipc('qa_stage', {result: JSON.stringify(value) || null});
    const waitFor = async name => {
        while (await stage() !== name) await new Promise(resolve => setTimeout(resolve, 150));
    };
    try {
        while (firstRender) await new Promise(resolve => setTimeout(resolve, 150));
        const initial = await stage();
        const login = await ipc('relay_autostart', {action: initial === 'first' ? 'enable' : 'status'});
        await stage({login});
        await waitFor('check');
        const offer = await ipc('relay_update', {action:'check'});
        await stage({offer});
        await waitFor('download');
        const version = offer.version;
        const downloaded = await ipc('relay_update', {action:'download', version});
        await stage({downloaded});
        await waitFor('install');
        const outcome = await ipc('relay_update', {action:'install', version});
        if (outcome.error) await stage({error:outcome.message});
    } catch (e) { await stage({error:String(e)}); }
})();
""")


def fixture(tree, target, out, *, old=False, future=False):
    if future:
        for name in ['Cargo.toml', 'Cargo.lock', 'desktop/Cargo.toml', 'desktop/Cargo.lock', 'desktop/tauri.conf.json']:
            path = tree/name
            source = path.read_text(encoding='utf-8')
            if name.endswith('.json'):
                cfg = json.loads(source)
                cfg['version'] = NEXT
                source = json.dumps(cfg)
            else:
                source, n = re.subn(r'(name = "praxis-relay(?:-desktop)?"\s+version = ")' + re.escape(VERSION) + '"', rf'\g<1>{NEXT}"', source)
                assert n == (2 if name == 'desktop/Cargo.lock' else 1)
            path.write_text(source, encoding='utf-8')
    else:
        path = tree/'src/update.rs'
        source = path.read_text(encoding='utf-8')
        pin = 'UKnzWbyUmobt+3oXBAd3K1MNQqq2qf4605cASHeLtAs='
        assert source.count(pin) == 1
        source = source.replace(pin, PUBLIC)
        # Substitute only transport, not release selection or any verification.
        start = source.index('{', source.index('async fn get('))
        end = source.index('\n}', start)
        source = source[:start+1] + '''
    let leaf = url.rsplit('/').next().unwrap();
    let root = PathBuf::from(std::env::var_os("QA_FEED").unwrap());
    let data = fs::read(root.join(leaf))?;
    ensure!(data.len() <= limit, "oversize");
    if leaf == "latest" {
        File::options().append(true).create(true).open(root.join("checks"))?.write_all(b"x")?;
    }
    if leaf.ends_with(".zip") {
        File::options().append(true).create(true).open(root.join("downloads"))?.write_all(b"x")?;
    }
    Ok(data)''' + source[end:]
        path.write_text(source, encoding='utf-8')
    out.mkdir()
    for binary, manifest in [(CLI, 'Cargo.toml'), (EXE, 'desktop/Cargo.toml')]:
        if old and binary == EXE:
            continue
        sp.run(['cargo', 'build', '--locked', '--release', '--manifest-path', manifest,
                '--target-dir', target], cwd=tree, check=True)
        shutil.copyfile(target/'release'/binary, out/binary)


def feed(folder, archive, version):
    folder.mkdir()
    data = archive.read_bytes()
    name = f'praxis-relay-{version}-windows-x64.zip'
    manifest = json.dumps(dict(repository='josephsteuerjr/praxis-relay', version=version,
                               assets={name:dict(bytes=len(data), sha256=hashlib.sha256(data).hexdigest())},
                               notes='Windows acceptance')).encode()
    (folder/'latest').write_text(json.dumps(dict(tag_name='v'+version, draft=False, prerelease=False)))
    (folder/'UPDATE.json').write_bytes(manifest)
    (folder/'UPDATE.json.sig').write_bytes(KEY.sign(manifest))
    (folder/name).write_bytes(data)
    return dict(os.environ, QA_FEED=str(folder), RELAY_CODEX_VERSION='0.180.0',
                RELAY_MODEL_DISCOVERY='off', RELAY_NO_BROWSER='1')


def run(tmp):
    target = ROOT/'target'
    candidate = ROOT/'candidate'
    stem = f'praxis-relay-{VERSION}-windows-x64'
    with zipfile.ZipFile(candidate/(stem+'.zip')) as a, zipfile.ZipFile(candidate/(stem+'-portable.zip')) as b:
        for z in [a, b]:
            passport = json.loads(z.read('BUILD-PASSPORT.json'))
            assert passport['commit'] == os.environ['GITHUB_SHA'] and passport['version'] == VERSION
            assert len(z.namelist()) == len(set(z.namelist())) == 10
            assert {f['name'] for f in passport['files']} == set(z.namelist()) - {'BUILD-PASSPORT.json'}
            for f in passport['files']:
                assert hashlib.sha256(z.read(f['name'])).hexdigest() == f['sha256']
        for name in [CLI, EXE]:
            assert a.read(name) == b.read(name.replace('.exe', f'-{VERSION}.exe'))
    old = tmp/'old'
    fixture(ROOT/'prior', target, old, old=True)
    auth = old/'local_auth'
    auth.mkdir()
    (auth/'marker').write_bytes(b'preserve')
    env = feed(tmp/'first', candidate/f'praxis-relay-{VERSION}-windows-x64.zip', VERSION)
    sp.run([old/CLI, 'update'], cwd=old, env=env, check=True, timeout=100)
    for name in [CLI, EXE]:
        sp.run([old/name, '--update-probe', VERSION], env=env, check=True, timeout=40)
    assert (auth/'marker').read_bytes() == b'preserve'
    print('Legacy CLI upgraded to packaged', VERSION, flush=True)

    work = tmp/'next'
    clean = tmp/'test-source'
    for tree in [clean, work]:
        shutil.copytree(ROOT, tree, ignore=shutil.ignore_patterns('.git', 'target', 'prior', 'candidate'))
    new = tmp/'new'
    fixture(work, target, new, future=True)
    sp.run(['python', 'packaging/bundle.py', 'windows', '--binaries', new, '--out', tmp/'pack',
            '--commit', os.environ['GITHUB_SHA']], cwd=work, check=True)
    folder = tmp/"Relay [тест] & O'Neil"
    instrument_webview(clean)
    fixture(clean, target, folder)
    current = folder/f'praxis-relay-desktop-{VERSION}.exe'
    (folder/EXE).rename(current)
    (folder/CLI).rename(folder/f'praxis-relay-headless-{VERSION}.exe')
    # Keep a complete, matching passport for the disposable test build.
    with zipfile.ZipFile(candidate/(stem+'-portable.zip')) as z:
        passport = json.loads(z.read('BUILD-PASSPORT.json'))
        for row in passport['files']:
            path = folder/row['name']
            if path.suffix == '.exe':
                row.update(bytes=path.stat().st_size, sha256=hashlib.sha256(path.read_bytes()).hexdigest())
            else:
                path.write_bytes(z.read(row['name']))
    (folder/'BUILD-PASSPORT.json').write_text(json.dumps(passport))
    (folder/'README.md').write_bytes(b'local documentation')
    auth = folder/'local_auth'
    auth.mkdir()
    settings = {'auto_check_updates': False, 'download_updates': True, 'notify_updates': False,
                'auto_start_api': True, 'port': port(), 'labels': {'primary': 'QA preserved'}}
    (auth/'settings.json').write_text(json.dumps(settings))
    (auth/'marker').write_bytes(b'preserve')
    archive = tmp/f'praxis-relay-{NEXT}-windows-x64.zip'
    # First switch from legacy names with a signed, CLI-only delivery.
    single = tmp/'single'
    single.mkdir()
    for name in [CLI, EXE]:
        shutil.copyfile(current if name == EXE else folder/f'praxis-relay-headless-{VERSION}.exe', single/name)
    (single/'README.md').write_bytes(b'unrelated')
    partial = tmp/'cli.zip'
    with zipfile.ZipFile(archive) as a, zipfile.ZipFile(partial, 'w') as z:
        passport = json.loads(a.read('BUILD-PASSPORT.json'))
        passport['files'] = [f for f in passport['files'] if f['name'] != EXE]
        for f in passport['files']:
            z.writestr(f['name'], a.read(f['name']))
        z.writestr('BUILD-PASSPORT.json', json.dumps(passport))
    sp.run([single/CLI, 'update'], cwd=single, env=feed(tmp/'cli-feed', partial, NEXT), check=True, timeout=100)
    wait(lambda: not (single/CLI).exists())
    assert (single/EXE).read_bytes() == current.read_bytes()
    assert (single/f'praxis-relay-headless-{NEXT}.exe').read_bytes() == (new/CLI).read_bytes()
    assert (single/'README.md').read_bytes() == b'unrelated'
    assert not (single/'BUILD-PASSPORT.json').exists()
    print('Single CLI switch preserved Desktop', flush=True)
    source = tmp/'second'
    env = feed(source, archive, NEXT)
    env['WEBVIEW2_USER_DATA_FOLDER'] = str(tmp/'browser')
    def ps(cmd):
        return sp.check_output(['powershell.exe', '-NoProfile', '-NonInteractive', '-Command', cmd], encoding='utf-8').strip()
    link = Path(ps("[Environment]::GetFolderPath('Startup','DoNotVerify')"))/'Praxis Relay.lnk'
    assert not link.exists()
    def linked_to(path):
        actual = ps("$s=New-Object -ComObject Shell.Application; $p=Join-Path ([Environment]::GetFolderPath('Startup','DoNotVerify')) 'Praxis Relay.lnk'; [Console]::OutputEncoding=[Text.Encoding]::UTF8; $l=$s.Namespace([IO.Path]::GetDirectoryName($p)).ParseName('Praxis Relay.lnk').GetLink(); $l.Path; $l.WorkingDirectory").lstrip('\ufeff').splitlines()
        return list(map(Path, actual)) == [path, path.parent]
    new_gui = folder/f'praxis-relay-desktop-{NEXT}.exe'
    new_cli = folder/f'praxis-relay-headless-{NEXT}.exe'
    result = source/'result'
    def request(name):
        print('QA request:', name, flush=True)
        (source/'stage').write_text(name)

    def reply(field):
        wait(lambda: result.is_file() or child.poll() is not None, 45)
        assert result.is_file(), child.returncode
        value = json.loads(result.read_bytes())
        result.unlink()
        assert field in value, value
        return value[field]

    try:
        for phase in ['first', 'repeat']:
            request(phase)
            child = sp.Popen([current], cwd=folder, env=env)
            login = reply('login')
            assert login['enabled'] and linked_to(current), login
            if phase == 'first':
                assert not (source/'downloads').exists() and not (source/'checks').exists()
                (folder/CACHE).write_bytes(archive.read_bytes()[:215])
            else:
                assert (source/'checks').read_bytes() == b'xx'
            request('check')
            offer = reply('offer')
            assert offer['version'] == NEXT, offer
            request('download')
            downloaded = reply('downloaded')
            assert downloaded['ready'] and not downloaded['error'], downloaded
            assert (source/'downloads').read_bytes() == b'x'
            assert (folder/CACHE).read_bytes() == archive.read_bytes()
            if phase == 'first':
                print('Startup, manual check and truncated archive OK', flush=True)
                key = (auth/'api-key.txt').read_bytes()
                # Interrupt after download, before switching. No second ZIP request.
                child.terminate()
                child.wait(timeout=20)
                time.sleep(2)
                shutil.copyfile(new/CLI, new_cli)
                shutil.copyfile(new/EXE, new_gui)
        request('install')
        wait(lambda: child.poll() is not None or result.is_file())
        assert not result.is_file(), result.read_bytes()
        assert child.returncode == 0, child.returncode
        wait(lambda: new_gui.exists() and new_cli.exists() and not current.exists())
        assert linked_to(new_gui)
        wait(lambda: not (folder/f'praxis-relay-headless-{VERSION}.exe').exists())
        status = json.loads(sp.check_output([new_cli, 'status'], env=env, timeout=30))
        assert status['version'] == NEXT and status['running'] and status['port'] == settings['port']
        assert (auth/'api-key.txt').read_bytes() == key and (auth/'marker').read_bytes() == b'preserve'
        assert (folder/'README.md').read_bytes() == b'local documentation'
        passport = json.loads((folder/'BUILD-PASSPORT.json').read_bytes())
        listed = {row['name'] for row in passport['files']}
        assert passport['version'] == NEXT and {new_gui.name, new_cli.name} <= listed
        assert 'README.md' not in listed
        for row in passport['files']:
            data = (folder/row['name']).read_bytes()
            assert len(data) == row['bytes'] and hashlib.sha256(data).hexdigest() == row['sha256']
        prefs = json.loads((auth/'settings.json').read_bytes())
        for field in ['auto_check_updates', 'download_updates', 'notify_updates', 'auto_start_api']:
            assert prefs[field] == settings[field] == status['settings'][field]
        assert prefs['labels']['primary'] == 'QA preserved'
        assert (source/'downloads').read_bytes() == b'x'
        print('Tauri recheck + download + interruption + restart OK', NEXT, flush=True)
    finally:
        link.unlink(missing_ok=True)
        for path in [current, new_gui]:
            # Disposable runner, exact fixture paths only.
            sp.run(['powershell.exe','-NoProfile','-Command',
                    'Get-Process | Where-Object { $_.Path -eq $env:QA_EXE } | Stop-Process -Force'],
                   env=dict(os.environ, QA_EXE=str(path)), check=True)


if __name__ == '__main__':
    assert os.environ.get('GITHUB_ACTIONS') == 'true' and os.environ.get('QA_RUNNER') == 'github-hosted'
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as temp:
        run(Path(temp).resolve())
