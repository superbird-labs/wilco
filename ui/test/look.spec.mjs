// The shared look layer: crew map, art references, icons.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import http from 'node:http';
import { chromium } from 'playwright-core';

const LOOK = path.resolve(import.meta.dirname, '../dropdown/look');
const { crewOf, CREW, pickOf, PICKS, setLooks, baseOf } = await import(path.join(LOOK, 'crew.js'));
const { SET, CATEGORIES } = await import(path.join(LOOK, 'set.js'));

test('crewOf maps known ids and falls back', () => {
  assert.ok(crewOf('MiniCPM5-15B-A2.5B').face.endsWith('crew-minicpm5.webp'));
  assert.ok(crewOf('qwen3.6-35b-a3b-fast').face.endsWith('crew-qwen36.webp'));
  assert.ok(crewOf('lfm3-omni-1b').face.endsWith('crew-omni.webp'), 'longest prefix wins');
  assert.ok(crewOf('LFM3-1.7B-x').face.endsWith('crew-lfm3.webp'));
  assert.equal(crewOf('my-own-model').name, '');
  assert.equal(crewOf('qwen3.6-35b-a3b-fast').name, 'Qwen3.6');
  assert.ok(crewOf('qwen3.6-35b-a3b-fast').small.endsWith('face-qwen36.webp'));
  for (const k in CREW) {
    assert.ok(fs.existsSync(new URL(CREW[k].face).pathname), k);
    assert.ok(fs.existsSync(new URL(CREW[k].small).pathname), `${k} small`);
    assert.ok(CREW[k].name, `${k} name`);
  }
  assert.equal(crewOf('gemma-4-26b-a4b').name, 'Gemma 4 26B');
});

test('pickOf is frozen', () => {
  assert.equal(pickOf('Huge-400B'), 'shopkeeper');
  assert.equal(pickOf('gemma-4-E2B-it-GGUF'), 'doctor');
  assert.equal(pickOf('gemma-4-E2B-it-Q4_K_M'), 'doctor');
  assert.equal(pickOf('Qwen3-Coder-30B-A3B-Instruct-Q4_K_M'), 'boots');
  assert.equal(pickOf('Qwen3-Coder-30B-A3B-Instruct-GGUF'), 'boots');
  assert.equal(pickOf('Mistral-Small-4-24B-Instruct-00001-of-00002'), 'night-train');
  assert.equal(pickOf('my-own-model'), 'crow');
  assert.equal(pickOf('unsloth/gemma-4-E2B-it-GGUF'), pickOf('gemma-4-E2B-it-Q4_K_M'), 'the owner prefix is not part of the key');
  assert.equal(pickOf('unsloth/gemma-4-E2B-it-GGUF'), 'doctor');
});

test('UD and mxfp4 quants do not split one model into two faces', () => {
  const base = pickOf('Qwen3.6-35B-A3B-GGUF');
  for (const id of ['Qwen3.6-35B-A3B-UD-IQ4_XS', 'Qwen3.6-35B-A3B-Q4_K_M', 'unsloth/Qwen3.6-35B-A3B-GGUF', 'Qwen3.6-35B-A3B-UD-Q4_K_XL', 'Qwen3.6-35B-A3B-MXFP4', 'Qwen3.6-35B-A3B-mxfp4_moe']) {
    assert.equal(pickOf(id), base, id);
  }
  assert.equal(pickOf('Qwen3.6-35B-A3B-UD-IQ4_XS'), pickOf('unsloth/Qwen3.6-35B-A3B-GGUF'));
  assert.equal(pickOf('gpt-oss-20b-mxfp4'), pickOf('gpt-oss-20b'));
});

test('a hand-edited look is cleaned or ignored', () => {
  try {
    setLooks({ a: { name: '  Dusty  ', line: ' Rides. ' } });
    assert.equal(crewOf('a').name, 'Dusty');
    assert.equal(crewOf('a').line, 'Rides.');
    setLooks({ a: { name: 'x'.repeat(60), line: 'y'.repeat(200) } });
    assert.equal(crewOf('a').name, 'x'.repeat(40));
    assert.equal(crewOf('a').line, 'y'.repeat(140));
    for (const bad of ['a\nb', 'a\tb', 'a\u202eb', 'a\u2066b', 'a\u2028b', '   ']) {
      setLooks({ a: { name: bad, line: bad } });
      const c = crewOf('a');
      assert.equal(c.name, '', JSON.stringify(bad));
      assert.equal(c.line, baseOf('a').line, JSON.stringify(bad));
      assert.equal(c.own, false);
    }
    setLooks({ a: { name: 7, line: {}, face: ['barber'] } });
    assert.equal(crewOf('a').own, false);
  } finally { setLooks({}); }
});

const FROZEN = `
    'barber', 'dealer', 'blacksmith', 'preacher', 'schoolteacher', 'piano-player', 'shopkeeper', 'doctor',
    'photographer', 'tailor', 'diner-cook', 'postmistress', 'innkeeper', 'trumpet-player', 'stargazer', 'gardener',
    'mayor', 'bandit-queen', 'stranger', 'bounty-hunter', 'bounty-hunter-w', 'gambler', 'deputy', 'ranger',
    'con-artist', 'safecracker', 'getaway-driver', 'smuggler', 'informant', 'fugitive', 'bounty-broker', 'harmonica-drifter',
    'rustler', 'rodeo-star', 'salvager', 'radio-op', 'pilot', 'mechanic', 'navigator', 'captain',
    'ships-cook', 'spacewalker', 'engineer', 'dock-master', 'cargo-hauler', 'medic', 'fuel-jockey', 'rookie',
    'old-spacer', 'tinkerer', 'asteroid-miner', 'ranch-bot', 'jukebox-bot', 'butler-bot', 'bartender-bot', 'mining-walker',
    'repair-drone', 'prospector-bot', 'robot-deputy', 'banjo-bot', 'clockwork-cat', 'iron-horse', 'vending-bot', 'beacon-bot',
    'brass-owl', 'chuckwagon-bot', 'big-fella', 'mail-bot', 'visor-horse', 'coyote', 'crow', 'lizard',
    'mule', 'armadillo', 'tortoise', 'bison', 'longhorn', 'ships-cat', 'hound', 'roadrunner',
    'mountain-lion', 'goat', 'hawk', 'owl', 'rooster', 'cactus-spirit', 'star-jelly', 'sand-worm',
    'tumbleweed', 'moon-moth', 'rock-pal', 'sky-whale', 'comet-fox', 'crystal-beetle', 'cloud-sheep', 'two-headed-lizard',
    'pocket-dragon', 'mushroom-walker', 'star-turtle', 'dune-yeti', 'lantern-fish', 'thunder-bird', 'hover-bike', 'steam-radio',
    'red-jet', 'lantern', 'stagecoach', 'night-train', 'rover', 'coffee-pot', 'compass', 'saddle',
    'boots', 'helmet', 'hauler', 'sand-skiff', 'music-box', 'guitar', 'rocket-sled'`.split(/[\s,']+/).filter(Boolean);

test('PICKS stays the first 119', () => {
  assert.ok(SET.length >= 119, `the face set holds ${SET.length} faces; it must keep at least the first 119`);
  assert.deepEqual(PICKS, FROZEN, 'a reorder or insert in prompts.json moved every face');
  assert.equal(PICKS.length, 119);
  assert.equal(PICKS[0], 'barber');
  assert.equal(PICKS[1], 'dealer');
});

test('a model without a known face gets one from the set', () => {
  const c = crewOf('my-own-model');
  assert.ok(c.face.endsWith('art/set/crow-portrait.webp'));
  assert.ok(c.small.endsWith('art/set/crow-face.webp'));
  assert.equal(c.line, 'The crow. Collects shiny things and secrets.');
  assert.equal(c.name, '');
  assert.equal(c.own, false);
  assert.ok(crewOf('qwen3.6-35b-a3b-fast').face.endsWith('crew-qwen36.webp'));
  assert.equal(baseOf('qwen3.6-35b-a3b-fast').set, null);
  assert.ok(crewOf('unsloth/Qwen3.6-35B-A3B-GGUF').face.endsWith('crew-qwen36.webp'), 'an owner prefix still finds the crew');
  assert.equal(baseOf('unsloth/Qwen3.6-35B-A3B-GGUF').set, null);
});

test("the person's look wins and goes back", () => {
  try {
    setLooks({ 'my-own-model': { name: 'Dusty', face: 'barber', line: 'Rides at dawn.' } });
    const c = crewOf('my-own-model');
    assert.equal(c.name, 'Dusty');
    assert.ok(c.face.endsWith('art/set/barber-portrait.webp'));
    assert.ok(c.small.endsWith('art/set/barber-face.webp'));
    assert.equal(c.line, 'Rides at dawn.');
    assert.equal(c.own, true);
    assert.equal(baseOf('my-own-model').set, 'crow');
    assert.equal(crewOf('my-own-model-2').own, false, 'exact id only');
    setLooks({ 'my-own-model': { face: 'nope' } });
    assert.ok(crewOf('my-own-model').face.endsWith('crow-portrait.webp'));
    setLooks({ 'qwen3.6-35b-a3b-fast': { name: 'Old Sal' } });
    assert.equal(crewOf('qwen3.6-35b-a3b-fast').name, 'Old Sal');
    assert.ok(crewOf('qwen3.6-35b-a3b-fast').face.endsWith('crew-qwen36.webp'));
  } finally { setLooks({}); }
  assert.equal(crewOf('my-own-model').name, '');
  assert.equal(crewOf('my-own-model').own, false);
  assert.equal(crewOf('qwen3.6-35b-a3b-fast').name, 'Qwen3.6');
});

test('the set matches prompts.json and stays light', () => {
  const dir = path.join(LOOK, 'art/set');
  const prompts = JSON.parse(fs.readFileSync(path.join(dir, 'prompts.json'), 'utf8'));
  assert.deepEqual(SET, prompts.map(p => ({ id: p.id, category: p.category, subject: p.subject, line: p.character_line })));
  for (const s of SET) assert.ok(CATEGORIES.includes(s.category), s.id);
  let bytes = 0;
  for (const s of SET) for (const f of [`${s.id}-portrait.webp`, `${s.id}-face.webp`]) {
    assert.ok(fs.existsSync(path.join(dir, f)), f);
    bytes += fs.statSync(path.join(dir, f)).size;
  }
  for (const f of fs.readdirSync(dir)) if (f.endsWith('.webp')) assert.ok(SET.some(s => f.startsWith(s.id + '-')), `${f} is not in the set`);
  assert.ok(bytes < 10_000_000, `${bytes} bytes`);
});

test('every art file the CSS names exists', () => {
  const css = fs.readFileSync(path.join(LOOK, 'look.css'), 'utf8');
  const urls = [...css.matchAll(/url\((?:"|')?(art\/[^)"']+)/g)].map(m => m[1]);
  assert.ok(urls.length >= 11);
  for (const u of urls) assert.ok(fs.existsSync(path.join(LOOK, u)), u);
  for (const f of ['fonts/archivo-100-900-latin.woff2', 'fonts/archivo-100-900-latin-ext.woff2', 'LICENSE-lucide.txt']) assert.ok(fs.existsSync(path.join(LOOK, f)), f);
});

test('ic builds svg without innerHTML', async () => {
  assert.ok(!/innerHTML/.test(fs.readFileSync(path.join(LOOK, 'icons.js'), 'utf8')));
  const server = http.createServer((req, res) => {
    const f = path.join(LOOK, decodeURIComponent(req.url.slice(1)));
    if (!fs.existsSync(f) || fs.statSync(f).isDirectory()) { res.writeHead(404); return res.end(); }
    res.writeHead(200, { 'Content-Type': 'text/javascript' }); res.end(fs.readFileSync(f));
  }).listen(0, '127.0.0.1');
  await new Promise(r => server.once('listening', r));
  const browser = await chromium.launch();
  try {
    const page = await browser.newPage();
    const base = `http://127.0.0.1:${server.address().port}`;
    await page.goto(base + '/icons.js');
    const r = await page.evaluate(async b => {
      const { ic } = await import(b + '/icons.js');
      const { wing, takeoff } = await import(b + '/wing.js');
      const names = 'history boxes max clip mic send stop check load vol copy again pen wave img file home users cpu gear search plus download close more chev thermo battery zap scan bulb ear brush power'.split(' ');
      const w = wing(); takeoff(w);
      return { svg: ic('mic') instanceof SVGElement, kids: ic('mic').childNodes.length, empty: names.filter(n => !ic(n).childNodes.length), cls: ic('mic', 'x').getAttribute('class'), vb: w.getAttribute('viewBox'), go: w.classList.contains('go') };
    }, base);
    assert.equal(r.svg, true); assert.ok(r.kids >= 1); assert.deepEqual(r.empty, []);
    assert.equal(r.cls, 'ic x'); assert.equal(r.vb, '20 127 49 42'); assert.equal(r.go, true);
  } finally { await browser.close(); server.close(); }
});

/* the bar widget's menu (desktop/omarchy/superbirdlabs.wilco) */
const WIDGET = path.resolve(import.meta.dirname, '../../desktop/omarchy/superbirdlabs.wilco');
// menu.js is a QML library: its first line is `.pragma library`, the rest plain JavaScript
const M = new Function(fs.readFileSync(path.join(WIDGET, 'menu.js'), 'utf8').replace(/^\.pragma library\n/, '') + '; return { startsWithComputer, shortcut, note, desk, call };')();

test('the bar menu reads start with the computer and the shortcuts as the app writes them', () => {
  const start = 'o.launch_on_start(os.getenv("HOME") .. "/.local/bin/wilco")\n';
  assert.equal(M.startsWithComputer(`-- Extra autostart processes.\n${start}`), true);
  assert.equal(M.startsWithComputer('-- o.launch_on_start("wilco")\n'), false, 'commented out');
  assert.equal(M.startsWithComputer(''), false);
  assert.equal(M.startsWithComputer('o.launch_on_start("wilco-notes")\n'), false, 'another program');
  assert.equal(M.startsWithComputer('o.launch_on_start("wilco")\n'), true);
  const binds = 'o.bind("SUPER + U", "Surogate", "surogate-cmd")\no.rebind("SUPER + A", "Ask Wilco", "wilco toggle") -- wilco:ask\no.rebind("SUPER + SHIFT + A", "Talk to Wilco out loud", "wilco talk") -- wilco:talk\n';
  assert.equal(M.shortcut(binds, 'ask'), 'Super A');
  assert.equal(M.shortcut(binds, 'talk'), 'Super Shift A');
  assert.equal(M.shortcut('o.bind("SUPER + U", "x", "y")', 'ask'), '');
  assert.equal(M.shortcut('o.rebind("<b>hi</b>", "x", "y") -- wilco:ask', 'ask'), '', 'only keys');
  assert.deepEqual(M.note('{"face":"/run/user/1000/wilco-face-lfm3.webp","frees":"2.1 GB"}'), { face: '/run/user/1000/wilco-face-lfm3.webp', frees: '2.1 GB' });
  assert.deepEqual(M.note('{"face":"http://x/y.webp","frees":3}'), { face: '', frees: '' });
  assert.deepEqual(M.note('oops'), { face: '', frees: '' });
});

test('while the private desk is up, the wing menu leads with Stop the private desk', () => {
  assert.equal(M.desk('up'), true);
  assert.equal(M.desk('up\n'), true);
  for (const odd of ['', 'down', 'oops', undefined]) assert.equal(M.desk(odd), false, String(odd));
  const qml = fs.readFileSync(path.join(WIDGET, 'BarWidget.qml'), 'utf8');
  const en = JSON.parse(fs.readFileSync(path.join(WIDGET, 'i18n/en.json'), 'utf8'));
  assert.equal(en['menu.desk.stop'], 'Stop the private desk');
  assert.match(qml, /\/wilco\.desk"/);
  assert.match(qml, /visible: root\.deskUp && root\.appState !== "off"/);
  assert.ok(qml.includes('root.wilco("desk stop")'));
  assert.ok(qml.indexOf('"menu.desk.stop"') < qml.indexOf('"menu.ask"'), 'above the usual items');
});

test('the bar reads the call the app writes: who is on it and whether it is muted; anything odd reads as no one', () => {
  assert.deepEqual(M.call('{"who":"MiniCPM5","muted":true}'), { who: 'MiniCPM5', muted: true });
  assert.deepEqual(M.call('{"who":"my-own-model-7b","muted":false}'), { who: 'my-own-model-7b', muted: false });
  assert.equal(M.call(`{"who":"${'x'.repeat(200)}","muted":false}`).who.length, 40, 'a long name is cut');
  assert.deepEqual(M.call('{"who":3,"muted":"yes"}'), { who: '', muted: false });
  assert.deepEqual(M.call('oops'), { who: '', muted: false });
});

test('during a call the wing is red, says who is on the line, and its menu leads with Mute and Hang up', () => {
  const qml = fs.readFileSync(path.join(WIDGET, 'BarWidget.qml'), 'utf8');
  const en = JSON.parse(fs.readFileSync(path.join(WIDGET, 'i18n/en.json'), 'utf8'));
  assert.equal(en['tooltip.call'], 'On a call with %1');
  assert.equal(en['tooltip.muted'], 'Muted');
  assert.match(qml, /onCall: appState === "call"/);
  assert.match(qml, /root\.onCall \? Commons\.Color\.urgent/, 'red is live');
  assert.match(qml, /\/wilco\.call"/);
  for (const k of ['menu.mute', 'menu.unmute', 'menu.hangup']) assert.ok(en[k] && qml.includes(`"${k}"`), k);
  for (const c of ['"call unmute"', '"call mute"', '"call hangup"']) assert.ok(qml.includes(c), c);
  // above the usual items
  assert.ok(qml.indexOf('"menu.hangup"') < qml.indexOf('"menu.ask"'));
});

test('every text in the bar widget is plain text, and every string it shows is in en.json', () => {
  const qml = fs.readFileSync(path.join(WIDGET, 'BarWidget.qml'), 'utf8');
  const texts = qml.split(/\n\s*Text \{/).slice(1);
  assert.equal(texts.length, 5, 'the menu header and its rows');
  for (const t of texts) assert.match(t.split(/\n\s*\}/)[0], /textFormat: Text\.PlainText/);
  const en = JSON.parse(fs.readFileSync(path.join(WIDGET, 'i18n/en.json'), 'utf8'));
  for (const [, key] of qml.matchAll(/strings\.t\("([^"]+)"\)/g)) assert.ok(key in en, key);
  for (const k of ['menu.ask', 'menu.open', 'menu.talk', 'menu.unload', 'menu.autostart', 'menu.settings', 'menu.quit']) assert.ok(qml.includes(`"${k}"`), k);
  for (const c of ['"toggle"', '"open"', '"talk"', '"unload-all"', '"autostart "', '"open settings"', '"quit"']) assert.ok(qml.includes(`root.wilco(${c}`), c);
});
