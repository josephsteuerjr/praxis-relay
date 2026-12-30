"""Offline WebView acceptance. python tests/update_ui.py [--channel msedge] [--out DIR]
Requires Playwright for Python and a Chromium browser. No native IPC or real profile.
"""

import argparse
import os
from pathlib import Path
from urllib.parse import unquote, urlsplit

from playwright.sync_api import expect, sync_playwright

UI = Path(__file__).resolve().parents[1] / 'desktop' / 'ui'
ORIGIN = 'http://relay-fixture.test/'
FIXTURE = r"""
const listeners = {};
window.calls = [];
window.fixture = {
  platform:'windows', version:'1.6.0', running:true, protocol_version:'0.180.0',
  accounts:[{configured:true, active:true, slot:'primary', email:'first@example.test'},
    {configured:false, slot:'secondary'}], events:[], login:{pending:false},
  auth_directory:'fixture/data', base_url:'http://127.0.0.1:5011/v1',
  settings:{port:5011, auto_check_updates:true, download_updates:true, notify_updates:true,
    labels:{primary:'Первая подписка', secondary:'Вторая подписка'},
    appearance:{theme:THEME, scale:SCALE, handwritten:true, grain:true, reduced_motion:true},
    defaults:{model:'',reasoning:'default',instructions_mode:'codex',instructions:'',parallel_tools:true}}
};
window.offer = {revision:1, version:'1.6.1', portable:true, ready:true, busy:false, deferred:false,
  message:'Обновление скачано и проверено.', error:false,
  notes:'• Исправлено отображение квот на главной странице.\n• Обновлена версия протокола Codex.'};
window.autorun = {supported:true, enabled:false, misplaced:false, message:'Автозапуск выключен.'};
window.emit = (name,payload) => listeners[name]({payload:structuredClone(payload)});
window.publish = patch => {
  Object.assign(offer, patch, {revision:offer.revision+1});
  emit('update-state',offer);
};
window.__TAURI__ = {
  event:{listen:async(name,handler)=>{ listeners[name]=handler; }},
  core:{invoke:async(command,args)=>{
    calls.push([command,args]);
    if(command==='relay_command') {
      if(args.op==='models') return {source:'live',models:[],data:[]};
      if(args.op==='update_ready') return '';
      if(args.op==='configure') {
        if(window.holdSave) await window.holdSave;
        if(window.failSave && 'auto_check_updates' in args.settings) throw 'Не удалось сохранить настройки.';
        Object.assign(fixture.settings,args.settings);
      } else if(args.op!=='status') throw new Error(args.op);
      return structuredClone(fixture);
    }
    if(command==='relay_autostart') {
      if(window.failStart) throw 'Нет доступа к папке.';
      if(args.action!=='status') {
        autorun.enabled=args.action!=='disable';
        autorun.misplaced=false;
        autorun.message=autorun.enabled?'Реле откроется при входе в систему.':'Автозапуск выключен.';
      }
      return structuredClone(autorun);
    }
    if(command!=='relay_update') throw new Error(command);
    if(args.action==='check') publish({deferred:false,ready:false,message:'Доступен новый выпуск.'});
    if(args.action==='download') publish({ready:true,message:'Обновление скачано и проверено.'});
    if(args.action==='later') publish({deferred:true});
    if(args.action==='install') {
      publish({busy:true,message:'Ожидаю завершения запросов…'});
      await new Promise(resolve=>window.finishInstall=resolve);
      publish({busy:false,error:true,message:'Не удалось запустить обновление. Проверь доступ к папке.'});
    }
    return structuredClone(offer);
  }}
};
"""


def serve(route):
    url = route.request.url
    assert url.startswith(ORIGIN), url
    path = (UI / (unquote(urlsplit(url).path[1:]) or 'index.html')).resolve()
    assert UI in path.parents and path.is_file(), path
    mime = {'.js':'text/javascript', '.mjs':'text/javascript', '.html':'text/html',
            '.css':'text/css', '.woff2':'font/woff2'}
    route.fulfill(path=path, content_type=mime[path.suffix])


def check(browser, theme, scale, width, height, out):
    context = browser.new_context(viewport={'width': width, 'height': height}, device_scale_factor=2)
    quiet = os.environ.get('RELAY_UI_QUIET_JS')
    context.add_init_script(Path(quiet).read_text(encoding='utf-8').strip() + '("chromium")' if quiet
                            else 'if (window.speechSynthesis) window.speechSynthesis.speak=()=>{};')
    context.add_init_script(FIXTURE.replace('THEME', repr(theme)).replace('SCALE', str(scale)))
    page = context.new_page()
    page.set_default_timeout(8000)
    errors = []
    page.on('pageerror', lambda e: errors.append(str(e)))
    page.on('console', lambda m: errors.append(m.text) if m.type == 'error' else None)
    page.route('**/*', serve)
    page.goto(ORIGIN)
    el = page.locator
    click = page.click
    js = page.evaluate
    set_update = lambda patch: js('patch => publish(patch)', patch)
    actions = lambda: js("calls.filter(([cmd,a])=>cmd==='relay_update' && a.action!=='status').map(c=>c[1])")

    def inspect(name, selector):
        js('document.fonts.ready')
        if out:
            prefix = out / f'{theme}-{scale}-{width}-{name}'
            page.screenshot(path=f'{prefix}.png', scale='css')
            if name in ('banner','details'):
                el(selector).screenshot(path=f'{prefix}@2x.png')
        for area in ('main', selector):
            assert el(area).evaluate('n=>n.scrollWidth<=n.clientWidth+1'), (area, width, theme, name)
        assert el(selector).evaluate('''n=>[...n.querySelectorAll('button:not([hidden])')].every(b=>{
          const box=b.getBoundingClientRect();return !box.width ||
            (box.x>=0 && box.right<=innerWidth && box.height>=24 && b.scrollWidth<=b.clientWidth+1);
        })'''), (selector, width, theme, name)

    expect(el('#update-title')).to_contain_text('1.6.1')
    inspect('banner', '#update-banner')
    el('#update-banner [data-update-details]').focus()
    page.keyboard.press('Enter')
    expect(el('#release-notes')).to_contain_text('Codex')
    inspect('details', '#update-dialog')
    page.keyboard.press('Escape')
    assert not actions()
    click('#update-banner [data-update-later]')
    expect(el('#update-banner')).to_be_hidden()
    assert actions() == [{'action':'later','version':'1.6.1'}]
    click('[data-page=settings]')
    click('[data-settings-tab=behavior]')
    inspect('behavior', '#settings-behavior')
    click('#autostart')
    expect(el('#autostart')).to_be_checked()
    assert js('autorun.enabled && !fixture.settings.auto_start_api && !fixture.settings.start_in_tray')
    js('window.failStart=true')
    click('#autostart')
    expect(el('#autostart')).to_be_checked()
    expect(el('#retry-autostart')).to_be_visible()
    js('window.failStart=false;autorun.misplaced=true;autorun.enabled=false')
    click('#retry-autostart')
    expect(el('#autostart')).to_be_disabled()
    click('#repair-autostart')
    expect(el('#autostart')).to_be_checked()
    click('#autostart')
    assert not js('autorun.enabled')
    master = el('[data-setting=auto_check_updates]')
    master.scroll_into_view_if_needed()
    el('#open-update-data').scroll_into_view_if_needed()
    inspect('preferences', '#update-preferences')
    # Tray details can open while configure is in flight. A duplicate change
    # and a successful save of a different path must not erase the failure.
    js('window.failSave=true; window.holdSave=new Promise(r=>window.finishSave=r); void 0')
    master.click()
    master.dispatch_event('change')
    click('[data-setting=start_in_tray]')
    js("emit('update-details','update')")
    click('#install-update')
    expect(el('#install-update')).to_be_disabled()
    assert not any(a['action']=='install' for a in actions())
    js('finishSave()')
    expect(el('#release-status')).to_contain_text('Не все настройки сохранены')
    assert js('fixture.settings.auto_check_updates && fixture.settings.start_in_tray')
    assert js("calls.filter(([cmd,a])=>a?.op==='configure' && 'auto_check_updates' in a.settings).length") == 2
    expect(master).to_be_checked()
    expect(el('#save-state')).to_have_text('Не сохранено')
    inspect('unsaved', '#update-dialog')
    set_update({'message':'Обновление готово.'})
    click('#install-update')
    expect(el('#release-status')).to_contain_text('Не все настройки сохранены')
    assert not any(a['action']=='install' for a in actions())
    click('#keep-saved-settings')
    click('#close-update')
    js("emit('update-details','update')")
    click('#install-update')
    expect(el('#keep-saved-settings')).not_to_be_checked()
    assert not any(a['action']=='install' for a in actions())
    click('#close-update')
    js('window.failSave=false')
    for key in ('notify_updates', 'download_updates', 'auto_check_updates'):
        click(f'[data-setting={key}]')
        assert js(f'fixture.settings.{key}===false')
    expect(el('#save-state')).to_have_text('Сохранено')
    expect(el('[data-setting=notify_updates]')).to_be_disabled()
    click('#open-update-data')
    assert actions()[-1] == {'action':'check','version':None}
    assert not js('fixture.settings.auto_check_updates')
    expect(el('#check-update')).to_be_enabled()
    inspect('manual', '#settings-data')
    click('#view-update')
    expect(el('#install-update')).to_have_text('Скачать и перезапустить')
    inspect('download', '#update-dialog')
    click('#download-update')
    assert actions()[-1] == {'action':'download','version':'1.6.1'}
    expect(el('#install-update')).to_have_text('Обновить и перезапустить')
    set_update({'version':'1.7.0', 'portable':False, 'notes':'<img onerror=alert(1)>\n' + 'x'*900})
    expect(el('#update-dialog')).to_be_hidden()
    js("emit('update-details','update')")
    expect(el('#install-update')).to_have_text('Открыть пакет')
    assert el('#release-notes img').count() == 0
    inspect('package', '#update-dialog')
    js("emit('update-state',{...offer,revision:0,version:'1.6.1'})")
    expect(el('#release-title')).to_contain_text('1.7.0')
    assert all(a['action'] != 'install' for a in actions())
    set_update({'portable':True, 'notes':''})
    click('#install-update')
    page.keyboard.press('Escape')
    expect(el('#update-dialog')).to_be_visible()
    expect(el('#install-update')).to_be_disabled()
    assert actions()[-1] == {'action':'install','version':'1.7.0'}
    js('finishInstall()')
    expect(el('#release-status')).to_contain_text('Не удалось')
    expect(el('#install-update')).to_be_enabled()
    inspect('error', '#update-dialog')
    set_update({'version':None,'ready':False,'error':False,'message':'Установлена последняя версия.'})
    expect(el('#install-update')).to_be_hidden()
    click('#close-update')
    expect(el('#update-banner')).to_be_hidden()
    click('[data-page=overview]')
    set_update({'version':'1.8.0','ready':False})
    click('#banner-action')
    assert actions()[-1] == {'action':'download','version':'1.8.0'}
    click('#banner-action')
    expect(el('#update-dialog')).to_be_visible()
    assert len([a for a in actions() if a['action']=='install']) == 1
    click('#close-update')
    click('[data-page=settings]')
    click('[data-settings-tab=behavior]')
    js('window.failSave=true')
    master.click()
    expect(master).not_to_be_checked()
    js("emit('update-details','update')")
    click('#install-update')
    expect(el('#keep-saved-settings')).to_be_visible()
    assert len([a for a in actions() if a['action']=='install']) == 1
    click('#keep-saved-settings')
    click('#install-update')
    assert actions()[-1] == {'action':'install','version':'1.8.0'}
    assert not js('fixture.settings.auto_check_updates')
    js('finishInstall()')
    expect(el('#install-update')).to_be_enabled()
    assert not errors, errors
    print('OK', theme, scale, width, height)
    context.close()


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--channel')
    parser.add_argument('--out', type=Path)
    args = parser.parse_args()
    if args.out:
        args.out.mkdir(parents=True, exist_ok=True)
    with sync_playwright() as pw:
        with pw.chromium.launch(channel=args.channel, args=['--disable-audio-output', '--mute-audio']) as browser:
            for size in [(1120,760), (720,560)]:
                for theme, scale in [('light',100), ('dark',130)]:
                    check(browser, theme, scale, *size, args.out)
            check(browser, 'light', 85, 780, 600, None)
            check(browser, 'dark', 115, 960, 680, None)
