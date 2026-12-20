// The Workshop page, driven in a real browser with the app's commands stubbed.
import { test, before, after } from 'node:test';
import assert from 'node:assert/strict';
import http from 'node:http';
import fs from 'node:fs';
import path from 'node:path';
import { chromium } from 'playwright-core';
import { createHash } from 'node:crypto';

// served the way the app serves it: the dropdown's folder, with the full app at app/
const ROOT = path.resolve(import.meta.dirname, '../dropdown');
const SHOTS = path.resolve(import.meta.dirname, process.env.SHOTS_TO_DOCS === '1' ? '../../docs/design/screens' : 'shots');
const TYPES = { '.html': 'text/html', '.js': 'text/javascript', '.css': 'text/css', '.woff2': 'font/woff2', '.webp': 'image/webp' };
let server, browser, url;

before(async () => {
  server = http.createServer((req, res) => {
    const f = path.join(ROOT, decodeURIComponent(new URL(req.url, 'http://x').pathname));
    if (!f.startsWith(ROOT) || !fs.existsSync(f) || fs.statSync(f).isDirectory()) { res.writeHead(404); return res.end(); }
    res.writeHead(200, { 'Content-Type': TYPES[path.extname(f)] || 'application/octet-stream' });
    fs.createReadStream(f).pipe(res);
  }).listen(0, '127.0.0.1');
  await new Promise(r => server.once('listening', r));
  url = `http://127.0.0.1:${server.address().port}/app/index.html`;
  browser = await chromium.launch();
  fs.mkdirSync(SHOTS, { recursive: true });
});
after(async () => { await browser?.close(); server?.close(); });

const now = Math.floor(Date.now() / 1000);
const PROJECTS = [
  { id: 'a1', name: 'linia-invoices', path: '~/code/linia-invoices', language: 'Rust', mode: 'risky', last_job: 'fixed the totals, committed 3f2a91c', last_used: now - 600, git: true },
  { id: 'b2', name: 'barn-planner', path: '~/code/barn-planner', language: 'TypeScript', mode: 'everything', last_job: 'undone', last_used: now - 86400, git: true },
  { id: 'c3', name: 'trail-notes', path: '~/Wilco/projects/trail-notes', language: 'Python', mode: 'free', last_job: 'kept', last_used: now - 86400 * 6, git: true },
  { id: 'd4', name: 'garden-sensors', path: '~/code/garden-sensors', language: null, mode: 'risky', last_job: null, last_used: now - 86400 * 15, git: false },
];
const view = (p, over = {}) => ({ id: p.id, name: p.name, path: p.path, branch: 'main', mode: p.mode, internet: false, internet_why: null, sandbox_why: null,
  who: 'Qwen3.6-35B-A3B-Q4_K_M', changed: [], terminal: [], job: null, ...over });

async function open(over = {}) {
  const page = await browser.newPage({ viewport: over.viewport ?? { width: 1440, height: 900 } });
  await page.addInitScript(s => {
    window.__calls = [];
    class Channel { constructor() { this.onmessage = () => {}; } }
    window.__TAURI__ = { core: { Channel, invoke: async (cmd, args) => {
      window.__calls.push([cmd, args]);
      if (cmd === 'list_sheets' || cmd === 'models') return [];
      if (cmd === 'roles') return { roles: [], tried: [] };
      const has = c => c in (window.__replies || {}) || c in (s.replies || {});
      // the open project is whatever workshop_open or workshop_new opened last, unless a test says otherwise
      if (cmd === 'workshop_view' && !has(cmd)) return window.__open ?? null;
      let r = cmd in (window.__replies || {}) ? window.__replies[cmd] : (s.replies || {})[cmd];
      // a reply per path, for the tree, the files and the diffs
      if (r && r.byPath) r = r.byPath[args.path] ?? { error: `No ${args.path} here.` };
      if (r && r.hang) return new Promise(() => {});
      if (r && r.error) throw r.error;
      if (cmd === 'workshop_open' || cmd === 'workshop_new') window.__open = r;
      return r ?? null;
    } } };
  }, { replies: { workshop_projects: { projects: PROJECTS, sandbox_why: null }, ...over.replies } });
  await page.goto(url + (over.hash ?? '#workshop'));
  await page.waitForSelector(over.hash === '#today' ? 'body[data-view="today"]' : '.workshop-page[data-view]');
  return page;
}
const calls = (page, cmd) => page.evaluate(c => window.__calls.filter(x => x[0] === c).map(x => x[1]), cmd);
const reply = (page, cmd, r) => page.evaluate(([c, x]) => { window.__replies = { ...window.__replies, [c]: x }; }, [cmd, r]);
const shop = '.workshop-page';

test('rail_has_workshop_and_route_shows_the_start', async () => {
  const page = await open({ hash: '#today' });
  const link = page.locator('.rail a.nav[data-page="workshop"]');
  assert.equal(await link.innerText(), 'Workshop');
  assert.equal(await page.locator('.rail a.nav[data-page="pictures"] + a.nav').getAttribute('data-page'), 'workshop', 'right after Pictures');
  assert.equal(await link.locator('svg.ic path').count() > 0, true, 'its terminal icon');
  await link.click();
  await page.waitForSelector(`${shop}[data-view="start"]`);
  assert.equal(await link.getAttribute('aria-current'), 'page');
  assert.ok(await page.locator(shop).isVisible());
  assert.equal(await page.locator(`${shop} h1`).innerText(), 'Workshop');
  assert.equal(await page.locator(`${shop} h2.echo`).innerText(), 'The workshop.');
  assert.equal(await page.locator(`${shop} h2.echo`).getAttribute('data-t'), 'The workshop.');
  assert.equal(await page.locator(`${shop} .lead`).innerText(), 'The crew reads, edits, runs and tests inside one folder. Nothing outside it, and every job can be undone.');
  assert.ok(await page.locator(`${shop} .work`).isHidden());
  assert.ok((await calls(page, 'workshop_view')).length >= 1);
});

test('an open project shows the work view', async () => {
  const page = await open({ replies: { workshop_view: view(PROJECTS[0]) } });
  assert.equal(await page.getAttribute(shop, 'data-view'), 'work');
  assert.ok(await page.locator(`${shop} .start`).isHidden());
});

test('workshop/<id> opens that project first', async () => {
  const page = await open({ hash: '#workshop/b2', replies: { workshop_open: view(PROJECTS[1]) } });
  assert.deepEqual(await calls(page, 'workshop_open'), [{ path: '~/code/barn-planner' }]);
  assert.equal(await page.getAttribute(shop, 'data-view'), 'work');
});

test('projects_list_with_mode_and_last_job', async () => {
  const page = await open();
  assert.equal(await page.locator(`${shop} .sec h4`).innerText(), 'Projects\nThe mode you chose is kept with each one');
  const rows = page.locator(`${shop} .pr`);
  assert.equal(await rows.count(), 4);
  assert.equal(await rows.nth(0).locator('b').innerText(), 'linia-invoices');
  assert.equal(await rows.nth(0).locator('small').innerText(), '~/code/linia-invoices, Rust. Last job: fixed the totals, committed 3f2a91c');
  assert.match(await rows.nth(0).locator('time').innerText(), /^Today \d{2}:\d{2}$/);
  assert.equal(await rows.nth(1).locator('time').innerText(), 'Yesterday');
  assert.equal(await rows.nth(0).locator('.pg').innerText(), 'Ask for risky');
  assert.equal(await rows.nth(1).locator('.pg').innerText(), 'Ask for everything');
  assert.equal(await rows.nth(2).locator('.pg').innerText(), 'Free in the sandbox');
  assert.equal(await rows.nth(1).locator('small').innerText(), '~/code/barn-planner, TypeScript. Last job: undone');
  // no project is chosen until one is picked, so nothing is started on its own
  assert.equal(await page.locator(`${shop} .chip`).count(), 0);
  assert.ok(await page.locator(`${shop} .who2`).isHidden());
  assert.ok(await page.locator(`${shop} .netrow`).isHidden());
  await reply(page, 'workshop_open', view(PROJECTS[1]));
  await rows.nth(1).click();
  await page.waitForSelector(`${shop} .chip`);
  assert.equal(await page.locator(`${shop} .chip`).innerText(), 'barn-planner');
  assert.deepEqual(await calls(page, 'workshop_open'), [{ path: '~/code/barn-planner' }]);
  assert.equal(await rows.nth(1).getAttribute('aria-pressed'), 'true');
  assert.equal(await page.locator(`${shop} .mode [aria-pressed="true"]`).innerText(), 'Ask for everything', 'the mode the project keeps');
  assert.equal(await page.locator(`${shop} .who2`).innerText(), 'Qwen3.6 does the work, from Roles');
  assert.equal(await page.getAttribute(shop, 'data-view'), 'start', 'picking stays on the start');
});

test('a_folder_without_git_says_so', async () => {
  const page = await open();
  assert.equal(await page.locator(`${shop} .pr`).nth(3).locator('small').innerText(), 'Not a git folder yet. Starting a job sets one up, so it can be undone.');
});

test('open a folder picks then opens it; closed chooser does nothing', async () => {
  const page = await open({ replies: { workshop_pick_folder: '/home/x/code/linia-invoices', workshop_open: view(PROJECTS[0]) } });
  await page.click(`${shop} button:text("Open a folder")`);
  await page.waitForSelector(`${shop} .chip`);
  assert.deepEqual(await calls(page, 'workshop_open'), [{ path: '/home/x/code/linia-invoices' }]);
  await reply(page, 'workshop_pick_folder', null);
  await page.click(`${shop} button:text("Open a folder")`);
  await page.waitForTimeout(100);
  assert.equal((await calls(page, 'workshop_open')).length, 1);
  await reply(page, 'workshop_pick_folder', '/etc');
  await reply(page, 'workshop_open', { error: 'That folder is a system folder. Pick a project folder.' });
  await page.click(`${shop} button:text("Open a folder")`);
  await page.waitForSelector(`${shop} .said:text("That folder is a system folder. Pick a project folder.")`);
});

test('new_project_name_field_creates_it', async () => {
  const page = await open({ replies: { workshop_new: view({ ...PROJECTS[2], id: 'n5', name: 'linia-site', path: '~/Wilco/projects/linia-site' }) } });
  assert.equal(await page.locator(`${shop} input.new-name`).count(), 0);
  await page.click(`${shop} button:text("New project")`);
  const field = page.locator(`${shop} input.new-name`);
  assert.ok(await field.evaluate(e => e === document.activeElement));
  await field.fill('linia-site');
  await field.press('Enter');
  await page.waitForSelector(`${shop} .chip:text("linia-site")`);
  assert.deepEqual(await calls(page, 'workshop_new'), [{ name: 'linia-site' }]);
  assert.equal(await page.locator(`${shop} input.new-name`).count(), 0, 'the field goes once made');
  assert.ok((await calls(page, 'workshop_projects')).length >= 2, 'the list is read again');
  await page.click(`${shop} button:text("New project")`);
  await page.locator(`${shop} input.new-name`).press('Escape');
  assert.equal(await page.locator(`${shop} input.new-name`).count(), 0, 'Esc puts it away');
});

test('mode_switch_updates_the_line_and_is_sent', async () => {
  const page = await open({ replies: { workshop_open: view(PROJECTS[0]), workshop_start: 'Qwen3.6-35B-A3B-Q4_K_M' } });
  await page.locator(`${shop} .pr`).nth(0).click();
  await page.waitForSelector(`${shop} .chip`);
  const line = page.locator(`${shop} .mode p`);
  assert.equal(await line.innerText(), 'Edits and tests run on their own. Asks before deleting many files, installing, rewriting history, or touching .env and git hooks.');
  await page.click(`${shop} .mode button:text("Ask for everything")`);
  assert.equal(await line.innerText(), 'Asks before every edit and every command.');
  await page.click(`${shop} .mode button:text("Free in the sandbox")`);
  assert.equal(await line.innerText(), 'Runs everything in the sandbox on its own. Asks only for the internet.');
  assert.deepEqual(await page.locator(`${shop} .mode button`).evaluateAll(b => b.map(x => x.getAttribute('aria-pressed'))), ['false', 'false', 'true']);
  await page.fill(`${shop} textarea`, 'Add a CSV export');
  await page.click(`${shop} button:text("Start")`);
  await page.waitForSelector(`${shop}[data-view="work"]`);
  const [c] = await calls(page, 'workshop_start');
  assert.equal(c.mode, 'free');
});

test('internet_unavailable_hides_the_switch_and_says_why', async () => {
  const page = await open({ replies: { workshop_open: view(PROJECTS[0]) } });
  await page.locator(`${shop} .pr`).nth(0).click();
  await page.waitForSelector(`${shop} .chip`);
  const sw = page.locator(`${shop} .netrow [role="switch"]`);
  assert.equal(await sw.getAttribute('aria-checked'), 'false');
  assert.equal(await page.locator(`${shop} .netrow p`).innerText(), "Off. Your own machine's services stay out of reach either way.");
  await sw.click();
  assert.equal(await sw.getAttribute('aria-checked'), 'true');
  assert.equal(await page.locator(`${shop} .netrow p`).innerText(), "On for this job. Your own machine's services stay out of reach.");
  assert.equal((await calls(page, 'workshop_internet')).length, 0, 'only sent with Start');

  const why = 'pasta is not installed, so the internet stays off. Install passt to turn it on.';
  await reply(page, 'workshop_open', view(PROJECTS[1], { internet_why: why }));
  await page.locator(`${shop} .pr`).nth(1).click();
  await page.waitForSelector(`${shop} .chip:text("barn-planner")`);
  assert.equal(await page.locator(`${shop} .netrow [role="switch"]`).count(), 0);
  assert.equal(await page.locator(`${shop} .netrow p`).innerText(), why);
});

test('with no sandbox the shop says every command asks', async () => {
  const line = 'No sandbox on Windows: every command asks.';
  const plain = await open({ replies: { workshop_view: view(PROJECTS[0]) } });
  assert.equal(await plain.getAttribute(shop, 'data-view'), 'work');
  assert.equal(await plain.locator(`${shop} .nosandbox:visible`).count(), 0, 'a sandbox here: no line');
  await plain.close();

  const v = view(PROJECTS[1], { sandbox_line: line });
  const page = await open({ replies: { workshop_view: v, workshop_open: v, workshop_start: 'Qwen3.6-35B-A3B-Q4_K_M' } });
  assert.equal(await page.getAttribute(shop, 'data-view'), 'work');
  assert.equal(await page.locator(`${shop} .nosandbox:visible`).count(), 1);
  assert.equal(await page.locator(`${shop} .nosandbox`).innerText(), line);
  // a job started again takes the view again: still one line
  await page.locator(`${shop} .newjob`).click();
  await page.locator(`${shop} .pr`).nth(1).click();
  await page.waitForSelector(`${shop} .chip`);
  await page.fill(`${shop} textarea`, 'Add a CSV export next to the PDF.');
  await page.locator(`${shop} button:text("Start")`).click();
  await page.waitForFunction(() => window.__calls.some(x => x[0] === 'workshop_start'));
  assert.equal(await page.locator(`${shop} .nosandbox`).count(), 1);
  assert.equal(await page.locator(`${shop} .nosandbox:visible`).count(), 1);
  await page.close();
});

test('start_needs_a_task_and_sends_mode_and_internet', async () => {
  const page = await open({ replies: { workshop_open: view(PROJECTS[0]), workshop_start: 'Qwen3.6-35B-A3B-Q4_K_M' } });
  const start = page.locator(`${shop} button:text("Start")`);
  await page.fill(`${shop} textarea`, 'Add a CSV export');
  assert.equal(await start.count(), 0, 'no project, no Start');
  assert.equal(await page.getAttribute(`${shop} textarea`, 'placeholder'), 'Say what to do');
  await page.locator(`${shop} .pr`).nth(0).click();
  await page.waitForSelector(`${shop} .chip`);
  assert.equal(await start.count(), 1);
  await page.fill(`${shop} textarea`, '   ');
  assert.equal(await start.count(), 0, 'no task, no Start');
  await page.fill(`${shop} textarea`, 'Add a CSV export next to the PDF.');
  await page.click(`${shop} .netrow [role="switch"]`);
  await start.click();
  await page.waitForSelector(`${shop}[data-view="work"]`);
  const c = await page.evaluate(() => { const a = window.__calls.find(x => x[0] === 'workshop_start')[1]; return { ...a, on: a.on?.constructor?.name }; });
  assert.deepEqual(c, { task: 'Add a CSV export next to the PDF.', mode: 'risky', internet: true, on: 'Channel' });
});

test('a start that fails says why and stays', async () => {
  const page = await open({ replies: { workshop_open: view(PROJECTS[0]), workshop_start: { error: 'Stop the job first.' } } });
  await page.locator(`${shop} .pr`).nth(0).click();
  await page.waitForSelector(`${shop} .chip`);
  await page.fill(`${shop} textarea`, 'Add a CSV export');
  await page.click(`${shop} button:text("Start")`);
  await page.waitForSelector(`${shop} .said:text("Stop the job first.")`);
  assert.equal(await page.getAttribute(shop, 'data-view'), 'start');
});

test('sandbox_missing_says_why_and_offers_no_start', async () => {
  const why = 'bwrap is not installed, so the workshop cannot run commands safely. Install bubblewrap.';
  const page = await open({ replies: { workshop_projects: { projects: PROJECTS, sandbox_why: why } } });
  assert.equal(await page.locator(`${shop} .start .why`).innerText(), why);
  assert.equal(await page.locator(`${shop} .pr`).count(), 0, 'no projects list');
  assert.equal(await page.locator(`${shop} .row2`).count(), 0, 'no Open a folder or New project');
  assert.equal(await page.locator(`${shop} .start textarea`).count(), 0);
  assert.equal(await page.locator(`${shop} button:text("Start")`).count(), 0);
  assert.equal(await page.locator(`${shop} h2.echo`).innerText(), 'The workshop.', 'the headline stays');
});

test('keys stay on the mode and the internet switch', async () => {
  const page = await open({ replies: { workshop_open: view(PROJECTS[0]) } });
  await page.locator(`${shop} .pr`).nth(0).click();
  await page.waitForSelector(`${shop} .chip`);
  const sw = page.locator(`${shop} .netrow [role="switch"]`);
  await sw.focus();
  await page.keyboard.press('Space');
  assert.equal(await sw.getAttribute('aria-checked'), 'true');
  assert.ok(await sw.evaluate(e => e === document.activeElement), 'Space keeps the keys on the switch');
  const free = page.locator(`${shop} .mode button:text("Free in the sandbox")`);
  await free.focus();
  await page.keyboard.press('Space');
  assert.equal(await free.getAttribute('aria-pressed'), 'true');
  assert.ok(await free.evaluate(e => e === document.activeElement), 'and on the mode');
});

test('a mode picked for an open project is kept with it', async () => {
  const page = await open({ replies: { workshop_open: view(PROJECTS[0]) } });
  await page.click(`${shop} .mode button:text("Ask for everything")`);
  assert.equal((await calls(page, 'workshop_mode')).length, 0, 'no project yet');
  await page.locator(`${shop} .pr`).nth(0).click();
  await page.waitForSelector(`${shop} .chip`);
  await page.click(`${shop} .mode button:text("Free in the sandbox")`);
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'workshop_mode'));
  assert.deepEqual(await calls(page, 'workshop_mode'), [{ mode: 'free' }]);
});

test('start checks the project is still the open one', async () => {
  const page = await open({ replies: { workshop_open: view(PROJECTS[0]) } });
  await page.locator(`${shop} .pr`).nth(0).click();
  await page.waitForSelector(`${shop} .chip`);
  await page.fill(`${shop} textarea`, 'Add a CSV export');
  await reply(page, 'workshop_view', view(PROJECTS[1]));
  await page.click(`${shop} button:text("Start")`);
  await page.waitForSelector(`${shop} .said:text("Another project was opened meanwhile. Pick the one to work in again.")`);
  assert.equal((await calls(page, 'workshop_start')).length, 0);
  assert.equal(await page.locator(`${shop} .chip`).count(), 0, 'nothing chosen');
  assert.equal(await page.locator(`${shop} button:text("Start")`).count(), 0);
});

test('start and new project send once while waiting', async () => {
  const page = await open({ replies: { workshop_open: view(PROJECTS[0]), workshop_start: { hang: true }, workshop_new: { hang: true } } });
  await page.locator(`${shop} .pr`).nth(0).click();
  await page.waitForSelector(`${shop} .chip`);
  await page.fill(`${shop} textarea`, 'Add a CSV export');
  const start = page.locator(`${shop} button:text("Start")`);
  await start.click();
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'workshop_start'));
  assert.ok(await start.isDisabled(), 'Start waits');
  await start.click({ force: true });
  assert.equal((await calls(page, 'workshop_start')).length, 1);
  await page.click(`${shop} button:text("New project")`);
  const field = page.locator(`${shop} input.new-name`);
  await field.fill('linia-site');
  await field.press('Enter');
  await field.press('Enter');
  await page.waitForTimeout(100);
  assert.equal((await calls(page, 'workshop_new')).length, 1);
});

test('project_names_are_text', async () => {
  const bad = '<img src=x onerror="window.__pwned=1">';
  const page = await open({ replies: { workshop_projects: { projects: [{ ...PROJECTS[0], name: bad, path: `~/code/${bad}`, last_job: bad }], sandbox_why: null }, workshop_open: view({ ...PROJECTS[0], name: bad }) } });
  assert.equal(await page.locator(`${shop} .pr b`).innerText(), bad);
  await page.locator(`${shop} .pr`).click();
  await page.waitForSelector(`${shop} .chip`);
  assert.equal(await page.locator(`${shop} .chip`).innerText(), bad);
  assert.equal(await page.locator(`${shop} img`).count(), 0);
  assert.equal(await page.evaluate(() => window.__pwned), undefined);
});

test('workshop-start screenshot', async () => {
  const page = await open({ replies: { workshop_open: view(PROJECTS[0]) } });
  await page.locator(`${shop} .pr`).nth(0).click();
  await page.waitForSelector(`${shop} .chip`);
  await page.fill(`${shop} textarea`, 'Add a CSV export next to the PDF: one row per invoice line, with the issued date and the total in euros.');
  await page.mouse.move(0, 0);
  await page.waitForTimeout(300);
  await page.screenshot({ path: `${SHOTS}/workshop-start.png` });
});

// ---- the work view: files and the live code view (s16 A, C) ----
const hhmm = s => new Date(s * 1000).toLocaleTimeString('en-GB', { hour: '2-digit', minute: '2-digit' });
const E = (name, o = {}) => ({ name, dir: false, ignored: false, changed: null, ...o });
const TREE = {
  '': [E('src', { dir: true }), E('tests', { dir: true }), E('examples', { dir: true }), E('target', { dir: true, ignored: true }), E('Cargo.toml'), E('README.md')],
  src: [E('lib.rs'), E('parse.rs'), E('render.rs')],
  tests: [E('totals.rs')],
  examples: [E('one.rs')],
};
const CHANGED = [
  { path: 'src/parse.rs', added: 5, removed: 1, binary: false, job: true, you: false },
  { path: 'tests/totals.rs', added: 38, removed: 0, binary: false, job: true, you: false },
];
const PARSE = [
  'use crate::vat::Vat;', '', '/// One line of a Linia invoice.', 'pub struct Line {', '    pub qty: u32,', '    pub unit_cents: i64,', '}', '',
  '/// The invoice total in cents, VAT included.', 'pub fn total(lines: &[Line]) -> i64 {', '    lines.iter().map(|l| l.unit_cents).sum()', '}', '',
  '#[cfg(test)]', 'mod tests {', '    // "</span><b>" stays text', '}',
].join('\n');
const OLD = '    lines.iter().map(|l| l.unit_cents).sum()';
const LIB = 'pub mod parse;\npub mod render;\n';
const file = (path, text) => ({ path, text, binary: false, size: text.length });
const FILES = { 'src/parse.rs': file('src/parse.rs', PARSE), 'src/lib.rs': file('src/lib.rs', LIB), 'Cargo.toml': file('Cargo.toml', '[package]\nname = "linia-invoices"\n') };
const DIFF = ['diff --git a/src/parse.rs b/src/parse.rs', 'index 3f2a91c..9c1f2e0 100644', '--- a/src/parse.rs', '+++ b/src/parse.rs',
  '@@ -10,3 +10,4 @@ pub struct Line {', ' pub fn total(lines: &[Line]) -> i64 {', `-${OLD}`, '+    lines', '+        .iter()', ' }', ''].join('\n');
const JOB = { id: 'j1', task: 'Totals come out wrong when a line has more than one item.', model: 'Qwen3.6-35B-A3B-Q4_K_M', running: true, turn: null, steps: [], waiting: null, summary: null, ended: null };

async function openWork(over = {}) {
  const page = await open({ viewport: over.viewport, replies: { workshop_view: view(PROJECTS[0], { changed: CHANGED, job: JOB, ...over.view }),
    workshop_tree: { byPath: over.tree ?? TREE }, workshop_read: { byPath: { ...FILES, ...over.files } }, workshop_diff: { byPath: { 'src/parse.rs': DIFF } }, ...over.replies } });
  await page.waitForSelector(`${shop} .tree .fr`);
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'workshop_watch'));
  return page;
}
const piece = (page, p) => page.evaluate(p => window.__calls.filter(c => c[0] === 'workshop_watch').at(-1)[1].on.onmessage(p), p);
const draft = (page, name, args, index = 0) => piece(page, { kind: 'CallDraft', index, name, args });
const ev = (page, e) => piece(page, { kind: 'Shop', e });
const row = path => `${shop} .tree .fr[data-path="${path}"]`;
const lines = (page, sel = '.cl') => page.locator(`${shop} .codep .code ${sel}`).evaluateAll(r => r.map(x => [x.querySelector('.no').textContent, x.querySelector('.tx').textContent]));
const status = page => page.locator(`${shop} .codep .ph .st`).innerText();
const focused = loc => loc.evaluate(e => e === document.activeElement);
const sha = t => createHash('sha256').update(t).digest('hex');
const STALE = 'The crew changed this file since you pinned it. Press Esc to see its version.';

test('partial_args_decode_unfinished_strings', async () => {
  const { partialArgs } = await import('../dropdown/app/shop-code.js');
  assert.deepEqual(partialArgs(''), {});
  assert.deepEqual(partialArgs('{"pa'), {});
  assert.deepEqual(partialArgs('{"path": "src/a.rs", "text": "fn main() {\\n    pri'), { path: 'src/a.rs', text: 'fn main() {\n    pri' });
  assert.deepEqual(partialArgs('{"path":"a.rs","text":"x\\'), { path: 'a.rs', text: 'x' }, 'a half escape waits');
  assert.deepEqual(partialArgs('{"path":"a.rs","text":"x\\u00'), { path: 'a.rs', text: 'x' }, 'a half \\u waits');
  assert.deepEqual(partialArgs('{"path":"a.rs","text":"\\"q\\" \\t\\u00e9\\ud83d'), { path: 'a.rs', text: '"q" \té' }, 'half a surrogate pair waits');
  assert.deepEqual(partialArgs('{"path":"a.rs","text":"\\ud83d\\ude00"}'), { path: 'a.rs', text: '😀' });
  assert.deepEqual(partialArgs('{"path": "b.rs", "old": "a\\nb", "new": "c", "extra": 3}'), { path: 'b.rs', old: 'a\nb', new: 'c' });
  assert.deepEqual(partialArgs('{"from": 3, "path": "c.rs", "x": {"y": "}"}, "new": "d'), { path: 'c.rs', new: 'd' }, 'other values skipped');
  assert.deepEqual(partialArgs('not json'), {});
});

test('highlight_marks_rust_and_keeps_text', async () => {
  const page = await open();
  const got = await page.evaluate(async () => {
    const { highlight, langOf } = await import('/app/highlight.js');
    const src = 'pub fn a() -> i64 { let s = "</span><b>x</b>"; 42 } // <img src=x onerror="window.__pwned=1">';
    const d = document.createElement('div');
    d.append(highlight(src, langOf('src/a.rs')));
    const plain = document.createElement('div');
    plain.append(highlight('<b>hi</b>', langOf('notes.txt')));
    return { text: d.textContent, same: d.textContent === src, spans: [...d.children].map(s => [s.className, s.textContent]), tags: d.querySelectorAll('b, img').length,
      plain: plain.innerHTML, langs: ['a.ts', 'b.py', 'c.go', 'd.sh', 'Cargo.toml', 'e.json', 'f.md'].map(langOf) };
  });
  assert.ok(got.same, 'every character kept');
  assert.equal(got.tags, 0, 'no markup from the text');
  assert.deepEqual(got.spans, [['k', 'pub'], ['k', 'fn'], ['k', 'let'], ['s', '"</span><b>x</b>"'], ['n', '42'], ['c', '// <img src=x onerror="window.__pwned=1">']]);
  assert.equal(got.plain, '&lt;b&gt;hi&lt;/b&gt;');
  assert.deepEqual(got.langs, ['js', 'python', 'go', 'sh', 'toml', 'json', null]);
  assert.equal(await page.evaluate(() => window.__pwned), undefined);
});

test('tree_marks_changes_and_the_live_file', async () => {
  const page = await openWork({ view: { changed: [...CHANGED, { path: 'src/render.rs', added: 6, removed: 1, binary: false, job: true, you: true }] } });
  // folders holding this job's changes open on their own
  await page.waitForSelector(row('src/parse.rs'));
  await page.waitForSelector(row('tests/totals.rs'));
  assert.equal(await page.locator(row('examples/one.rs')).count(), 0, 'a folder without changes stays shut');
  assert.equal(await page.locator(`${row('src/parse.rs')} .dc`).innerText(), '+5 −1');
  assert.equal(await page.locator(`${row('tests/totals.rs')} .dc`).innerText(), '+38');
  assert.equal(await page.locator(`${row('src/lib.rs')} .dc`).count(), 0);
  assert.equal(await page.locator(`${row('src/render.rs')} .you`).count(), 1, 'you edited it');
  assert.equal(await page.locator(`${row('src/parse.rs')} .you`).count(), 0);
  const target = page.locator(row('target'));
  assert.ok(await target.evaluate(e => e.classList.contains('ign')), 'ignored folders dim');
  assert.equal(await target.evaluate(e => e.tagName), 'DIV', 'and are not opened');
  assert.equal(await page.locator(`${shop} .fnote b`).innerText(), '3 files changed in this job');
  assert.equal(await page.locator(`${shop} .fnote span`).innerText(), 'You also edited render.rs while it ran.');
  assert.equal(await page.locator(`${shop} .tree .fr.live`).count(), 0);

  await draft(page, 'write_file', '{"path": "tests/totals.rs", "text": "use linia');
  await page.waitForSelector(`${row('tests/totals.rs')}.live`);
  assert.equal(await page.locator(`${shop} .tree .fr.live`).count(), 1, 'only the one being written is red');

  // keys stay where they are while the marks change
  const lib = page.locator(row('src/lib.rs'));
  await lib.focus();
  await reply(page, 'workshop_tree', { byPath: { ...TREE, src: [...TREE.src, E('csv.rs')] } });
  await ev(page, { type: 'files', changed: [...CHANGED, { path: 'Cargo.toml', added: 1, removed: 0, binary: false, job: true, you: false }, { path: 'src/csv.rs', added: 40, removed: 0, binary: false, job: true, you: false }] });
  await page.waitForSelector(row('src/csv.rs'));
  assert.equal(await page.locator(`${row('Cargo.toml')} .dc`).innerText(), '+1');
  assert.equal(await page.locator(`${row('src/csv.rs')} .dc`).innerText(), '+40');
  assert.equal(await page.locator(`${row('src/render.rs')} .you`).count(), 0, 'the marks follow the list');
  assert.equal(await page.locator(`${shop} .fnote b`).innerText(), '4 files changed in this job');
  assert.ok(await focused(lib), 'focus kept');

  await page.locator(row('src/parse.rs')).click();
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'workshop_diff'));
  assert.deepEqual(await calls(page, 'workshop_diff'), [{ path: 'src/parse.rs' }], 'a changed file opens as its diff');
  await lib.click();
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'workshop_read' && c[1].path === 'src/lib.rs'));
  await page.locator(row('examples')).click();
  await page.waitForSelector(row('examples/one.rs'));
  await page.locator(row('examples')).click();
  assert.equal(await page.locator(row('examples/one.rs')).count(), 0, 'a folder closes again');
});

test('files note says when the project was saved', async () => {
  const page = await openWork();
  assert.equal(await page.locator(`${shop} .fnote b`).innerText(), '2 files changed in this job');
  const at = now - 300;
  await ev(page, { type: 'saved', at });
  await page.waitForSelector(`${shop} .fnote span`);
  assert.equal(await page.locator(`${shop} .fnote span`).innerText(), `Saved as they were at ${hhmm(at)}, so Undo can put them back.`);
});

test('code_view_follows_a_draft_line_by_line', async () => {
  const page = await openWork();
  assert.equal(await page.locator(`${shop} .codep .follow`).innerText(), 'Following Qwen3.6');
  await draft(page, 'write_file', '{"path": "src/csv.rs", "text": "use std::io;\\n');
  await draft(page, 'write_file', 'fn a() {}\\n');
  await draft(page, 'write_file', 'pub fn wri');
  await page.waitForFunction(() => document.querySelectorAll('.workshop-page .codep .cl.live').length === 3);
  assert.equal(await page.locator(`${shop} .codep .ph .path`).innerText(), 'src/csv.rs');
  assert.equal(await status(page), 'Writing line 3');
  assert.ok(await page.locator(`${shop} .codep .ph .st`).evaluate(e => e.classList.contains('lv')), 'red while it writes');
  assert.deepEqual(await lines(page), [['1', 'use std::io;'], ['2', 'fn a() {}'], ['3', 'pub fn wri']]);
  assert.equal(await page.locator(`${shop} .codep .car`).count(), 1);
  assert.equal(await page.locator(`${shop} .codep .cl:last-child .car`).count(), 1, 'the caret at the end');
  assert.equal(await page.locator(`${shop} .codep .cl:last-child .tx .k`).first().innerText(), 'pub', 'coloured as it grows');

  await ev(page, { type: 'wrote', path: 'src/csv.rs', text: 'use std::io;\nfn a() {}\npub fn write() {}\n' });
  await page.waitForFunction(() => !document.querySelector('.workshop-page .codep .cl.live'));
  assert.equal(await page.locator(`${shop} .codep .car`).count(), 0);
  assert.equal(await status(page), '');
  assert.deepEqual((await lines(page)).at(-1), ['3', 'pub fn write() {}']);

  // following off: the view stays where it is
  await page.click(`${shop} .codep .follow`);
  assert.equal(await page.locator(`${shop} .codep .follow`).innerText(), 'Follow Qwen3.6');
  assert.equal(await page.locator(`${shop} .codep .follow`).getAttribute('aria-pressed'), 'false');
  await draft(page, 'write_file', '{"path": "src/other.rs", "text": "x', 1);
  await page.waitForTimeout(100);
  assert.equal(await page.locator(`${shop} .codep .ph .path`).innerText(), 'src/csv.rs');
});

test('edit_shows_old_and_new_then_settles', async () => {
  const page = await openWork();
  await draft(page, 'edit_file', `{"path": "src/parse.rs", "old": ${JSON.stringify(OLD)}, "new": "    lines\\n        .iter()`);
  await page.waitForSelector(`${shop} .codep .cl.del`);
  assert.deepEqual(await lines(page, '.cl.del'), [['11', OLD]], 'the old line stays');
  assert.deepEqual(await lines(page, '.cl.live'), [['11', '    lines'], ['12', '        .iter()']]);
  assert.equal(await status(page), 'Writing line 12');
  const all = await lines(page);
  assert.deepEqual(all[9], ['10', 'pub fn total(lines: &[Line]) -> i64 {'], 'the file around it');
  assert.deepEqual(all.at(-1), ['18', '}']);
  assert.equal(await page.locator(`${shop} .codep .code :is(img, b)`).count(), 0);
  await piece(page, { kind: 'Step', id: 's1', tool: 'pen', text: 'Editing src/parse.rs', done_text: 'Edited src/parse.rs' });
  const edited = PARSE.replace(OLD, '    lines\n        .iter()\n        .sum()');
  await reply(page, 'workshop_read', { byPath: { ...FILES, 'src/parse.rs': file('src/parse.rs', edited) } });
  await ev(page, { type: 'edited', path: 'src/parse.rs', line: 11, old: OLD, new: '    lines\n        .iter()\n        .sum()' });
  await page.waitForFunction(() => !document.querySelector('.workshop-page .codep :is(.cl.live, .cl.del)'));
  assert.deepEqual((await lines(page)).slice(10, 13), [['11', '    lines'], ['12', '        .iter()'], ['13', '        .sum()']]);
  assert.equal(await status(page), '');
});

test('pinned_file_does_not_follow_and_saves_with_ctrl_s', async () => {
  const page = await openWork({ replies: { workshop_save: null } });
  assert.ok(await page.locator(`${shop} .codep .pin`).isHidden(), 'nothing to pin yet');
  await page.locator(row('src/lib.rs')).click();
  await page.waitForFunction(() => document.querySelector('.workshop-page .codep .ph .path')?.textContent === 'src/lib.rs');
  const pin = page.locator(`${shop} .codep .pin`);
  assert.equal(await pin.getAttribute('aria-label'), 'Pin this file');
  await pin.click();
  const ta = page.locator(`${shop} .codep textarea`);
  await ta.waitFor();
  assert.equal(await ta.inputValue(), LIB);
  assert.equal(await status(page), 'Pinned. Edit here, Ctrl S saves');
  assert.equal(await pin.getAttribute('aria-pressed'), 'true');
  await ta.focus();
  await page.keyboard.press('End');
  await draft(page, 'write_file', '{"path": "src/csv.rs", "text": "use std::io;\\nfn');
  await page.waitForSelector(`${row('src/parse.rs')}`);
  await page.waitForTimeout(50);
  assert.equal(await page.locator(`${shop} .codep .ph .path`).innerText(), 'src/lib.rs', 'pinned, so it stays');
  assert.ok(await focused(ta), 'the keys stay in the file');
  await ta.press('Control+End');
  await page.keyboard.type('pub mod csv;\n');
  // the file as the save leaves it, read back after
  await reply(page, 'workshop_read', { byPath: { ...FILES, 'src/lib.rs': file('src/lib.rs', LIB + 'pub mod csv;\n') } });
  await ta.press('Control+s');
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'workshop_save'));
  assert.deepEqual(await calls(page, 'workshop_save'), [{ path: 'src/lib.rs', text: LIB + 'pub mod csv;\n', base: sha(LIB) }], 'with the text it started from');
  await ta.press('Escape');
  assert.equal(await page.locator(`${shop} .codep textarea`).count(), 0, 'Esc leaves');
  assert.equal(await pin.getAttribute('aria-pressed'), 'false');
  assert.equal(await status(page), '');
  assert.deepEqual((await lines(page)).at(-1), ['3', 'pub mod csv;'], 'the saved text');

  await reply(page, 'workshop_save', { error: 'src/lib.rs is over 8 MB, so Wilco does not save it here.' });
  await pin.click();
  await ta.press('Control+s');
  await page.waitForSelector(`${shop} .codep .said:text("src/lib.rs is over 8 MB, so Wilco does not save it here.")`);
  await ta.fill('changed');
  await ta.press('Escape');
  assert.deepEqual((await lines(page)).at(-1), ['3', 'pub mod csv;'], 'Esc does not save');
});

test('a pinned save refuses when the crew changed the file', async () => {
  const page = await openWork({ replies: { workshop_save: null } });
  await page.locator(row('src/lib.rs')).click();
  await page.waitForFunction(() => document.querySelector('.workshop-page .codep .ph .path')?.textContent === 'src/lib.rs');
  await page.click(`${shop} .codep .pin`);
  const ta = page.locator(`${shop} .codep textarea`);
  await ta.waitFor();
  await ta.press('Control+End');
  await page.keyboard.type('// mine\n');
  const theirs = LIB + 'pub mod csv;\n';
  await reply(page, 'workshop_read', { byPath: { ...FILES, 'src/lib.rs': file('src/lib.rs', theirs) } });
  await ev(page, { type: 'wrote', path: 'src/lib.rs', text: theirs });
  await page.waitForFunction(() => document.querySelector('.workshop-page .codep .ph .st')?.textContent === 'Changed since you pinned it. Esc shows its version.');
  assert.ok(await page.locator(`${shop} .codep .ph .st`).evaluate(e => e.classList.contains('lv')), 'it needs you');
  assert.equal(await ta.inputValue(), LIB + '// mine\n', 'your text stays in the editor');
  await ta.press('Control+s');
  await page.waitForSelector(`${shop} .codep .said:text("${STALE}")`);
  assert.equal((await calls(page, 'workshop_save')).length, 0, 'nothing saved over it');
  await ta.press('Escape');
  await page.waitForFunction(() => document.querySelector('.workshop-page .codep .cl:last-child .tx')?.textContent === 'pub mod csv;');

  // the backend refuses too, for a change the page did not hear of
  await page.click(`${shop} .codep .pin`);
  await reply(page, 'workshop_save', { error: STALE });
  await ta.press('Control+s');
  await page.waitForSelector(`${shop} .codep .said:text("${STALE}")`);
  assert.deepEqual((await calls(page, 'workshop_save')).at(-1), { path: 'src/lib.rs', text: theirs, base: sha(theirs) });
});

test('a pinned save read back as something else marks the editor stale', async () => {
  const page = await openWork({ replies: { workshop_save: null } });
  await page.locator(row('src/lib.rs')).click();
  await page.waitForFunction(() => document.querySelector('.workshop-page .codep .ph .path')?.textContent === 'src/lib.rs');
  await page.click(`${shop} .codep .pin`);
  const ta = page.locator(`${shop} .codep textarea`);
  await ta.waitFor();
  await ta.press('Control+End');
  await page.keyboard.type('// mine\n');
  // a command wrote the file between the check and the write
  await reply(page, 'workshop_read', { byPath: { ...FILES, 'src/lib.rs': file('src/lib.rs', 'pub mod theirs;\n') } });
  await ta.press('Control+s');
  await page.waitForFunction(() => document.querySelector('.workshop-page .codep .ph .st')?.textContent === 'Changed since you pinned it. Esc shows its version.');
  assert.ok(await page.locator(`${shop} .codep .ph .st`).evaluate(e => e.classList.contains('lv')));
  assert.equal(await ta.inputValue(), LIB + '// mine\n', 'your text stays in the editor');
  await ta.press('Control+s');
  await page.waitForSelector(`${shop} .codep .said:text("${STALE}")`);
  assert.equal((await calls(page, 'workshop_save')).length, 1, 'no second save over it');
});

test('a pinned save keeps CRLF line endings', async () => {
  const crlf = 'pub mod parse;\r\npub mod render;\r\n';
  const saved = crlf + 'pub mod csv;\r\n';
  const page = await openWork({ replies: { workshop_save: null }, files: { 'src/lib.rs': file('src/lib.rs', crlf) } });
  await page.locator(row('src/lib.rs')).click();
  await page.waitForFunction(() => document.querySelector('.workshop-page .codep .ph .path')?.textContent === 'src/lib.rs');
  await page.click(`${shop} .codep .pin`);
  const ta = page.locator(`${shop} .codep textarea`);
  await ta.waitFor();
  // unchanged, so another file opens without the save-first line
  await page.locator(row('src/parse.rs')).click();
  await page.waitForFunction(() => document.querySelector('.workshop-page .codep .ph .path')?.textContent === 'src/parse.rs');
  await page.locator(row('src/lib.rs')).click();
  await page.waitForFunction(() => document.querySelector('.workshop-page .codep .ph .path')?.textContent === 'src/lib.rs');
  await page.click(`${shop} .codep .pin`);
  await ta.waitFor();
  await ta.press('Control+End');
  await page.keyboard.type('pub mod csv;\n');
  await reply(page, 'workshop_read', { byPath: { ...FILES, 'src/lib.rs': file('src/lib.rs', saved) } });
  await ta.press('Control+s');
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'workshop_save'));
  assert.deepEqual(await calls(page, 'workshop_save'), [{ path: 'src/lib.rs', text: saved, base: sha(crlf) }]);
  await page.waitForTimeout(100);
  assert.equal(await status(page), 'Pinned. Edit here, Ctrl S saves', 'read back the same, so not stale');
});

test('one watch channel for the page, however often it is shown', async () => {
  const page = await openWork();
  await page.evaluate(() => { location.hash = '#today'; });
  await page.waitForSelector('body[data-view="today"]');
  await page.evaluate(() => { location.hash = '#workshop'; });
  await page.waitForFunction(() => window.__calls.filter(c => c[0] === 'workshop_watch').length >= 2);
  const [n, distinct] = await page.evaluate(() => { const w = window.__calls.filter(c => c[0] === 'workshop_watch').map(c => c[1].on); return [w.length, new Set(w).size]; });
  assert.ok(n >= 2, 'registered again for the open project');
  assert.equal(distinct, 1, 'always the same channel, so the backend keeps one');
});

test('a long draft paints the lines around the caret', async () => {
  const page = await openWork();
  const text = Array.from({ length: 1000 }, (_, i) => `let l${i + 1} = ${i + 1};`).join('\\n');
  await draft(page, 'write_file', `{"path": "src/big.rs", "text": "${text}`);
  await page.waitForSelector(`${shop} .codep .car`);
  assert.equal(await page.locator(`${shop} .codep .cl:not(.gap)`).count(), 600);
  assert.deepEqual((await lines(page))[0], ['', '400 lines above']);
  assert.deepEqual((await lines(page)).at(-1), ['1000', 'let l1000 = 1000;']);
  assert.equal(await status(page), 'Writing line 1000');
});

test('an edit whose old text is not in the file shows nothing until it lands', async () => {
  const page = await openWork();
  await page.locator(row('src/lib.rs')).click();
  await page.waitForFunction(() => document.querySelector('.workshop-page .codep .ph .path')?.textContent === 'src/lib.rs');
  await draft(page, 'edit_file', '{"path": "src/parse.rs", "old": "fn nowhere()", "new": "fn somewhere()"}');
  await page.waitForTimeout(150);
  assert.equal(await page.locator(`${shop} .codep :is(.cl.del, .cl.live)`).count(), 0);
  assert.equal(await page.locator(`${shop} .codep .ph .path`).innerText(), 'src/lib.rs');
  assert.equal(await status(page), '');
});

test('a pin that hides hands the keys to Follow', async () => {
  const page = await openWork();
  await page.locator(row('src/lib.rs')).click();
  await page.waitForFunction(() => document.querySelector('.workshop-page .codep .ph .path')?.textContent === 'src/lib.rs');
  const pin = page.locator(`${shop} .codep .pin`);
  await pin.focus();
  await draft(page, 'write_file', '{"path": "src/csv.rs", "text": "x');
  await page.waitForSelector(`${shop} .codep .cl.live`);
  assert.ok(await pin.isHidden());
  assert.ok(await focused(page.locator(`${shop} .codep .follow`)), 'the keys are not lost');
});

test('waiting_edit_is_dashed_until_yes_and_gone_on_no', async () => {
  const page = await openWork();
  await draft(page, 'edit_file', `{"path": "src/parse.rs", "old": ${JSON.stringify(OLD)}, "new": "    lines\\n        .iter()"}`);
  await piece(page, { kind: 'Step', id: 's1', tool: 'pen', text: 'Editing src/parse.rs', done_text: 'Edited src/parse.rs' });
  await piece(page, { kind: 'Approve', id: 's1', what: 'Edit src/parse.rs', rule: 'Asks before every edit and every command.' });
  await page.waitForSelector(`${shop} .codep .cl.ghost`);
  assert.equal(await page.locator(`${shop} .codep .cl.ghost`).count(), 2, 'the new lines dashed');
  assert.equal(await page.locator(`${shop} .codep .cl.live`).count(), 0);
  assert.equal(await page.locator(`${shop} .codep .car`).count(), 0);
  assert.equal(await status(page), 'Waiting for your yes');
  await piece(page, { kind: 'StepFailed', id: 's1', text: 'Not done: you said no' });
  await page.waitForFunction(() => !document.querySelector('.workshop-page .codep :is(.cl.ghost, .cl.del)'));
  assert.deepEqual(await lines(page), PARSE.split('\n').map((t, i) => [String(i + 1), t]), 'the file as it is');
  assert.equal(await page.locator(`${shop} .tree .fr.live`).count(), 0);

  await piece(page, { kind: 'Turn', n: 2, of: 60, secs: 30, of_secs: 1800, used: 10 });
  await draft(page, 'edit_file', `{"path": "src/parse.rs", "old": ${JSON.stringify(OLD)}, "new": "    0"}`);
  await piece(page, { kind: 'Step', id: 's2', tool: 'pen', text: 'Editing src/parse.rs', done_text: 'Edited src/parse.rs' });
  await piece(page, { kind: 'Approve', id: 's2', what: 'Edit src/parse.rs' });
  await page.waitForSelector(`${shop} .codep .cl.ghost`);
  assert.deepEqual(await lines(page, '.cl.ghost'), [['11', '    0']], 'only this turn\'s draft');
  await ev(page, { type: 'edited', path: 'src/parse.rs', line: 11, old: OLD, new: '    0' });
  await page.waitForFunction(() => !document.querySelector('.workshop-page .codep .cl.ghost'));
});

test('diff_toggle_shows_changes_since_the_snapshot', async () => {
  const page = await openWork();
  const at = now - 900;
  await ev(page, { type: 'saved', at });
  assert.ok(await page.locator(`${shop} .codep .difft`).isHidden(), 'no file, no toggle');
  await page.locator(row('src/parse.rs')).click();
  await page.waitForSelector(`${shop} .codep .cl.add`);
  assert.equal(await status(page), `Changes since ${hhmm(at)}`);
  assert.deepEqual(await lines(page), [['', '9 lines the same'], ['10', 'pub fn total(lines: &[Line]) -> i64 {'], ['11', OLD], ['11', '    lines'], ['12', '        .iter()'], ['13', '}']]);
  assert.equal(await page.locator(`${shop} .codep .cl.del`).count(), 1);
  assert.equal(await page.locator(`${shop} .codep .cl.add`).count(), 2);
  const t = page.locator(`${shop} .codep .difft`);
  assert.equal(await t.getAttribute('aria-pressed'), 'true');
  assert.equal(await t.getAttribute('aria-label'), 'Show the changes');
  await t.click();
  await page.waitForFunction(() => !document.querySelector('.workshop-page .codep .cl.add'));
  assert.equal(await t.getAttribute('aria-pressed'), 'false');
  assert.ok(await focused(t), 'the keys stay on the toggle');
  assert.equal(await status(page), '');
  assert.equal((await lines(page)).length, PARSE.split('\n').length);
  await t.click();
  await page.waitForSelector(`${shop} .codep .cl.add`);
  await page.locator(row('src/lib.rs')).click();
  await page.waitForFunction(() => !document.querySelector('.workshop-page .codep .cl.add'));
  assert.ok(await page.locator(`${shop} .codep .difft`).isHidden(), 'an unchanged file has no changes to show');
});

test('big files, big folders and odd names stay bounded and text', async () => {
  const bad = '<img src=x onerror=window.__pwned=1>.rs';
  const many = Array.from({ length: 1200 }, (_, i) => E(`f${i}.rs`));
  const long = ['let '.repeat(1000), ...Array.from({ length: 5999 }, (_, i) => `line ${i + 2}`)].join('\n');
  const page = await openWork({ view: { changed: [] }, tree: { ...TREE, '': [...TREE[''], E(bad), E('big', { dir: true })], big: many }, files: { [bad]: file(bad, long), 'Cargo.lock': { error: 'Too big to show here (3.1 MB).' } } });
  assert.equal(await page.locator(row(bad)).innerText(), bad);
  await page.locator(row('big')).click();
  await page.waitForSelector(row('big/f0.rs'));
  assert.equal(await page.locator(`${shop} .tree .fr[data-path^="big/"]`).count(), 1000);
  assert.equal(await page.locator(`${shop} .tree .more`).innerText(), 'and 200 more');
  await page.locator(row(bad)).click();
  await page.waitForSelector(`${shop} .codep .cl.gap`);
  assert.equal(await page.locator(`${shop} .codep .cl:not(.gap)`).count(), 5000);
  assert.equal(await page.locator(`${shop} .codep .cl.gap`).innerText(), 'and 1000 more lines');
  assert.equal(await page.locator(`${shop} .codep .cl`).first().locator('.tx span').count(), 0, 'a line over 2000 characters stays plain');
  assert.equal(await page.locator(`${shop} .codep .ph .path`).innerText(), bad);
  assert.equal(await page.locator(`${shop} img`).count(), 0);
  assert.equal(await page.evaluate(() => window.__pwned), undefined);
});

test('a file that cannot be shown says why', async () => {
  const page = await openWork({ files: { 'README.md': { error: 'Too big to show here (3.1 MB).' }, 'Cargo.toml': { path: 'Cargo.toml', text: '', binary: true, size: 10 } } });
  await page.locator(row('README.md')).click();
  await page.waitForSelector(`${shop} .codep .said:text("Too big to show here (3.1 MB).")`);
  assert.ok(await page.locator(`${shop} .codep .pin`).isHidden(), 'nothing to edit');
  await page.locator(row('Cargo.toml')).click();
  await page.waitForSelector(`${shop} .codep .said:text("Cargo.toml is not text, so it is not shown here.")`);
});

test('the work view offers the way back to the projects', async () => {
  const page = await openWork({ view: { job: { ...JOB, running: false } } });
  const back = page.locator(`${shop} header .proj`);
  assert.equal(await back.locator('b').innerText(), 'linia-invoices');
  assert.equal(await back.locator('.br').innerText(), 'main');
  assert.equal(await back.getAttribute('aria-label'), 'Switch project');
  await back.click();
  await page.waitForSelector(`${shop}[data-view="start"]`);
  assert.equal(await page.locator(`${shop} .chip`).innerText(), 'linia-invoices', 'the open project stays chosen');
  assert.ok(await back.isHidden());
  const again = page.locator(`${shop} header .back`);
  assert.equal(await again.innerText(), 'Back to linia-invoices');
  assert.ok(await focused(again), 'the keys land on the way back');
  await again.click();
  await page.waitForSelector(`${shop}[data-view="work"]`);
  assert.ok(await page.locator(row('src/parse.rs')).isVisible(), 'the files as they were');
  assert.ok(await again.isHidden());
});

// ---- the terminal and the header (s16 A, B) ----
const term = `${shop} .term`;
const cmds = page => page.locator(`${term} .cmd`).evaluateAll(r => r.map(x => [x.querySelector('.p').textContent + x.querySelector('.c').textContent, x.querySelector('.ex').textContent, x.classList.contains('wait')]));
const said = page => page.locator(`${term} .said`).innerText();

test('ansi_colours_become_spans_and_text_stays_text', async () => {
  const page = await open();
  const got = await page.evaluate(async () => {
    const { ansi } = await import('/app/shop-term.js');
    const into = (...parts) => {
      const d = document.createElement('div');
      let st = {};
      for (const t of parts) { const r = ansi(t, st); d.append(r.frag); st = r.state; }
      return d;
    };
    const d = into('\x1b[31mred\x1b[0m plain \x1b[1;94mbb\x1b[22m n\x1b[38;5;3my\x1b[39m\x1b]0;title\x07\x1b[2K\x1b[?25lz\x07 <b>x</b>\t1');
    return {
      text: d.textContent, tags: d.querySelectorAll('b').length,
      spans: [...d.querySelectorAll('span')].map(s => [s.className, s.textContent]),
      cr: into('10%', '\r50%').textContent, crOne: into('a\rb\nc').textContent, crlf: into('x\r', '\ny').textContent,
      cut: [...into('a\x1b[3', '1mb').querySelectorAll('span')].map(s => [s.className, s.textContent]),
      bright: [...into('\x1b[90mg\x1b[97mw').querySelectorAll('span')].map(s => s.className),
    };
  });
  assert.equal(got.text, 'red plain bb nyz <b>x</b>\t1', 'escapes gone, text kept');
  assert.equal(got.tags, 0, 'no markup from the output');
  assert.deepEqual(got.spans, [['a1', 'red'], ['a12 ab', 'bb'], ['a12', ' n'], ['a3', 'y']]);
  assert.equal(got.cr, '50%', 'a carriage return rewrites the line');
  assert.equal(got.crOne, 'b\nc');
  assert.equal(got.crlf, 'x\ny', 'CRLF across pieces is a newline');
  assert.deepEqual(got.cut, [['a1', 'b']], 'an escape cut between pieces still colours');
  assert.deepEqual(got.bright, ['a8', 'a15']);
});

test('commands_show_who_and_exit', async () => {
  const bad = '<img src=x onerror="window.__pwned=1">';
  const page = await openWork({ view: { terminal: [
    { type: 'cmd_start', who: 'model', command: 'cargo test', cwd: '', net: false },
    { type: 'out', who: 'model', text: 'running 1 test\ntest counts_quantity ... \x1b[31mFAILED\x1b[0m\n' },
    { type: 'cmd_end', who: 'model', exit: 101, ms: 2900, why: null },
    { type: 'cmd_start', who: 'you', command: `echo '${bad}'`, cwd: '', net: false },
    { type: 'out', who: 'you', text: `${bad}\n` },
    { type: 'cmd_end', who: 'you', exit: null, ms: 400, why: 'Stopped' },
  ] } });
  await page.waitForSelector(`${term} .cmd`);
  assert.deepEqual(await cmds(page), [['qwen3.6 $ cargo test', 'exit 101 after 2.9 s', false], [`you $ echo '${bad}'`, 'stopped', false]]);
  assert.equal(await page.locator(`${term} .a1`).innerText(), 'FAILED');
  // the output sits under its command, a line per line
  const [cmdBox, outBox] = await page.locator(`${term} .tblk`).first().evaluate(b => [b.querySelector('.cmd'), b.querySelector('.o')].map(x => x.getBoundingClientRect().toJSON()));
  assert.ok(outBox.top >= cmdBox.bottom, 'under the command');
  assert.ok(outBox.height >= 2 * 19 - 1, `two lines, newline kept: ${outBox.height}`);
  assert.equal(await page.locator(`${shop} img`).count(), 0);
  assert.equal(await page.evaluate(() => window.__pwned), undefined);

  await ev(page, { type: 'waiting', command: 'cargo add chrono' });
  await page.waitForFunction(() => document.querySelectorAll('.workshop-page .term .cmd').length === 3);
  assert.deepEqual((await cmds(page)).at(-1), ['qwen3.6 $ cargo add chrono', 'waiting for your yes', true]);
  assert.equal(await page.locator(`${term} .cmd.wait .ex`).evaluate(e => getComputedStyle(e).color), 'rgb(224, 72, 61)', 'red: it needs you');
  await ev(page, { type: 'cmd_start', who: 'model', command: 'cargo add chrono', cwd: '', net: true });
  assert.deepEqual((await cmds(page)).at(-1), ['qwen3.6 $ cargo add chrono', 'running', false], 'the same line, now running');
  await ev(page, { type: 'out', who: 'model', text: '    Adding chrono v0.4\n' });
  await ev(page, { type: 'cmd_end', who: 'model', exit: 0, ms: 1234, why: null });
  assert.deepEqual((await cmds(page)).at(-1), ['qwen3.6 $ cargo add chrono', 'exit 0 after 1.2 s', false]);
  assert.equal(await page.locator(`${term} .cmd`).count(), 3);

  // a yes never given: the line says it did not run
  await ev(page, { type: 'waiting', command: 'rm -r target' });
  await piece(page, { kind: 'StepFailed', id: 's9', text: 'Not done: you said no' });
  assert.deepEqual((await cmds(page)).at(-1), ['qwen3.6 $ rm -r target', 'not run', false]);

  // the trash clears the view
  await page.click(`${term} .ph .hb`);
  assert.equal(await page.locator(`${term} .cmd`).count(), 0);
  assert.equal(await page.locator(`${term} .ph .hb`).getAttribute('aria-label'), 'Clear the terminal');
  // its label shows on hover only
  await page.mouse.move(0, 0);
  assert.ok(await page.locator(`${term} .ph .hb .tip`).isHidden());
  await page.hover(`${term} .ph .hb`);
  assert.ok(await page.locator(`${term} .ph .hb .tip`).isVisible());
});

test('a wait still awaited comes back with the view, an answered one does not', async () => {
  const terminal = [{ type: 'waiting', command: 'cargo add chrono' }];
  let page = await openWork({ view: { terminal, job: { ...JOB, waiting: { kind: 'Approve', id: 's3', what: 'Installs a package', typed: 'cargo add chrono' } } } });
  await page.waitForSelector(`${term} .cmd`);
  assert.deepEqual(await cmds(page), [['qwen3.6 $ cargo add chrono', 'waiting for your yes', true]]);
  page = await openWork({ view: { terminal } });
  await page.waitForSelector(`${term} .cmd`);
  assert.deepEqual(await cmds(page), [['qwen3.6 $ cargo add chrono', 'not run', false]]);
});

test('terminal_keeps_200_kb_per_command', async () => {
  const page = await openWork();
  await ev(page, { type: 'cmd_start', who: 'model', command: 'yes', cwd: '', net: false });
  // 1 MB in 16 KB pieces, then one piece of 300 KB
  await page.evaluate(() => {
    const on = window.__calls.filter(c => c[0] === 'workshop_watch').at(-1)[1].on;
    const chunk = 'y\n'.repeat(8192);
    for (let i = 0; i < 64; i++) on.onmessage({ kind: 'Shop', e: { type: 'out', who: 'model', text: chunk } });
    on.onmessage({ kind: 'Shop', e: { type: 'out', who: 'model', text: 'z'.repeat(300 << 10) } });
  });
  const left = await page.locator(`${term} .cut`).innerText();
  assert.match(left, /^\d+ KB left out here; the whole log is kept in Sessions\.$/);
  const kept = await page.locator(`${term} .tblk`).evaluate(b => b.textContent.length - b.querySelector('.cut').textContent.length - b.querySelector('.cmd').textContent.length);
  assert.ok(kept <= 200 << 10, `${kept}`);
  assert.ok(kept > 190 << 10, `${kept}`);
  assert.ok((await page.locator(`${term} .tblk`).evaluate(b => b.textContent)).endsWith('z'.repeat(1000)), 'the newest output is there');
  const frame = await page.evaluate(() => new Promise(r => { const t = performance.now(); requestAnimationFrame(() => r(performance.now() - t)); }));
  assert.ok(frame < 200, `the page answers within 200 ms, took ${frame}`);
  const t0 = Date.now();
  await page.click(`${term} .ph .hb`);
  assert.ok(Date.now() - t0 < 1000);
  assert.equal(await page.locator(`${term} .tblk`).count(), 0);
});

test('a line rewritten by a carriage return counts what stays, not what was wiped', async () => {
  const page = await openWork();
  await ev(page, { type: 'cmd_start', who: 'model', command: 'cargo build', cwd: '', net: false });
  // a progress line rewritten 200 times: 1 KB stays on screen, 200 KB went by
  await page.evaluate(() => {
    const on = window.__calls.filter(c => c[0] === 'workshop_watch').at(-1)[1].on;
    for (let i = 0; i < 200; i++) on.onmessage({ kind: 'Shop', e: { type: 'out', who: 'model', text: 'p'.repeat(1024) + '\r' } });
    on.onmessage({ kind: 'Shop', e: { type: 'out', who: 'model', text: '\n' + 'q'.repeat(150 << 10) } });
  });
  assert.equal(await page.locator(`${term} .cut`).textContent(), '', 'nothing is left out: 151 KB fit the head and the tail');
  const kept = await page.locator(`${term} .tblk`).evaluate(b => b.textContent.length - b.querySelector('.cmd').textContent.length);
  assert.equal(kept, 1024 + 1 + (150 << 10));
});

test('a long rewritten line drops its nodes once they leave the tail', async () => {
  const page = await openWork();
  await ev(page, { type: 'cmd_start', who: 'model', command: 'yes', cwd: '', net: false });
  // one line with no newline, past head and tail, then a \r: the wipe touches only what is on screen
  await page.evaluate(() => {
    const on = window.__calls.filter(c => c[0] === 'workshop_watch').at(-1)[1].on;
    for (let i = 0; i < 40; i++) on.onmessage({ kind: 'Shop', e: { type: 'out', who: 'model', text: 'y'.repeat(16 << 10) } });
    on.onmessage({ kind: 'Shop', e: { type: 'out', who: 'model', text: '\rdone\n' } });
  });
  const text = b => b.textContent.length - (b.querySelector('.cut')?.textContent.length ?? 0) - b.querySelector('.cmd').textContent.length;
  assert.equal(await page.locator(`${term} .tblk`).evaluate(text), 5, 'the rewritten line is all that shows');
  // what left the tail long ago is not wiped twice, so the tail still keeps 100 KB
  await page.evaluate(() => {
    const on = window.__calls.filter(c => c[0] === 'workshop_watch').at(-1)[1].on;
    for (let i = 0; i < 16; i++) on.onmessage({ kind: 'Shop', e: { type: 'out', who: 'model', text: 'z'.repeat(15 << 10) + '\n' } });
  });
  const kept = await page.locator(`${term} .tblk`).evaluate(text);
  assert.ok(kept <= (100 << 10) + 5, `${kept}`);
});

test('extend_follows_the_command_own_limit', async () => {
  const page = await openWork({ view: { job: { ...JOB, command_left: null } } });
  await ev(page, { type: 'cmd_start', who: 'model', command: 'cargo test', cwd: '', net: false, limit: 61 });
  await page.locator(`${shop} header .extend`).waitFor({ state: 'visible', timeout: 4000 });
});

test('person_command_goes_to_the_shell', async () => {
  const page = await openWork({ replies: { workshop_shell: null } });
  const input = page.locator(`${term} .tin input`);
  assert.equal(await input.getAttribute('placeholder'), 'Type a command, it runs here in the sandbox');
  assert.equal(await page.locator(`${term} .tin .p`).innerText(), 'you $');
  await input.fill('cargo test');
  await input.press('Enter');
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'workshop_shell'));
  assert.deepEqual(await calls(page, 'workshop_shell'), [{ project: 'a1', command: 'cargo test' }], 'for the project shown');
  assert.equal(await input.inputValue(), '');
  assert.ok(await focused(input), 'the keys stay in the field');
  // output arriving keeps the keys there
  await ev(page, { type: 'cmd_start', who: 'you', command: 'cargo test', cwd: '', net: false });
  await ev(page, { type: 'out', who: 'you', text: 'running 3 tests\n' });
  assert.ok(await focused(input));
  await reply(page, 'workshop_shell', { error: 'Type a command first.' });
  await input.fill('ls');
  await input.press('Enter');
  await page.waitForFunction(() => document.querySelector('.workshop-page .term .said')?.textContent === 'Type a command first.');
  assert.equal(await input.inputValue(), 'ls', 'kept to try again');
});

test('ctrl_c_restarts_the_shell', async () => {
  const page = await openWork({ replies: { workshop_shell_break: null } });
  const input = page.locator(`${term} .tin input`);
  await input.focus();
  await input.press('Control+c');
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'workshop_shell_break'));
  assert.deepEqual(await calls(page, 'workshop_shell_break'), [{ project: 'a1' }]);
  // with text selected, Ctrl C copies
  await input.fill('cargo build');
  await input.selectText();
  await input.press('Control+c');
  await page.waitForTimeout(50);
  assert.equal((await calls(page, 'workshop_shell_break')).length, 1);
});

test('interactive_programs_say_so', async () => {
  const page = await openWork({ replies: { workshop_shell: null } });
  const input = page.locator(`${term} .tin input`);
  for (const c of ['vim src/a.rs', 'EDITOR=x less notes.txt', 'git log | less', '/usr/bin/top']) {
    await input.fill(c);
    await input.press('Enter');
    assert.equal(await said(page), 'The workshop terminal does not run interactive programs.');
    assert.equal(await input.inputValue(), c);
  }
  assert.equal((await calls(page, 'workshop_shell')).length, 0, 'nothing sent');
  await input.fill('cat vimrc');
  await input.press('Enter');
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'workshop_shell'));
  assert.equal(await said(page), '');
});

test('mode_switch_mid_job_calls_workshop_mode', async () => {
  const page = await openWork({ replies: { workshop_mode: null } });
  const seg = page.locator(`${shop} header .hseg`);
  assert.deepEqual(await seg.locator('button').allInnerTexts(), ['Ask for everything', 'Ask for risky', 'Free in the sandbox']);
  assert.equal(await seg.locator('[aria-pressed="true"]').innerText(), 'Ask for risky');
  const free = seg.locator('button[data-mode="free"]');
  await free.click();
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'workshop_mode'));
  assert.deepEqual(await calls(page, 'workshop_mode'), [{ mode: 'free' }]);
  assert.equal(await free.getAttribute('aria-pressed'), 'true');
  assert.ok(await focused(free), 'the keys stay on the switch');
  await reply(page, 'workshop_mode', { error: 'Could not keep the mode in Wilco\'s data: disk full.' });
  await seg.locator('button[data-mode="everything"]').click();
  await page.waitForFunction(() => document.querySelector('.workshop-page .term .said')?.textContent.startsWith('Could not keep'));
});

test('internet_switch_and_header_line', async () => {
  const page = await openWork({ replies: { workshop_internet: null } });
  const line = page.locator(`${term} .ph span`).first();
  assert.equal(await line.innerText(), 'In the sandbox, no internet');
  const sw = page.locator(`${shop} header .hnet .sw`);
  assert.equal(await sw.getAttribute('aria-checked'), 'false');
  assert.equal(await page.locator(`${shop} header .hnet`).innerText(), 'Internet');
  await sw.click();
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'workshop_internet'));
  assert.deepEqual(await calls(page, 'workshop_internet'), [{ project: 'a1', on: true }]);
  assert.equal(await sw.getAttribute('aria-checked'), 'true');
  assert.equal(await line.innerText(), 'In the sandbox, internet on for this job');
  assert.ok(await focused(sw));
  await reply(page, 'workshop_internet', { error: 'The internet switch needs pasta. Install passt.' });
  await sw.click();
  await page.waitForFunction(() => document.querySelector('.workshop-page .term .said')?.textContent === 'The internet switch needs pasta. Install passt.');
  assert.equal(await sw.getAttribute('aria-checked'), 'true', 'unchanged when it fails');

  const why = 'The internet switch needs pasta. Install passt.';
  const off = await openWork({ view: { internet_why: why } });
  assert.equal(await off.locator(`${shop} header .hnet .sw`).count(), 0, 'no switch that cannot work');
  assert.equal(await off.locator(`${shop} header .hnet`).getAttribute('title'), why);
});

test('stop_is_red_while_live_and_new_job_after', async () => {
  const page = await openWork({ replies: { stop: null } });
  const stop = page.locator(`${shop} header .stop`);
  assert.equal(await stop.innerText(), 'Stop');
  assert.equal(await stop.evaluate(e => getComputedStyle(e).backgroundColor), 'rgb(224, 72, 61)');
  assert.ok(await page.locator(`${shop} header .newjob`).isHidden());
  // the project stays while a job runs
  await page.click(`${shop} header .proj`);
  assert.equal(await said(page), 'Stop the job first.');
  assert.equal(await page.getAttribute(shop, 'data-view'), 'work');
  await stop.click();
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'stop'));
  await ev(page, { type: 'ended', summary: { files: [], added: 0, removed: 0, commands: [], tests: null, ms: 1000, steps: 1 } });
  assert.ok(await stop.isHidden());
  const next = page.locator(`${shop} header .newjob`);
  assert.equal(await next.innerText(), 'New job');
  await next.click();
  await page.waitForSelector(`${shop}[data-view="start"]`);
  assert.ok(await focused(page.locator(`${shop} .jobc textarea`)), 'straight to what to do');
  assert.equal(await page.locator(`${shop} .chip`).innerText(), 'linia-invoices');

  // a job started elsewhere (the panel) shows Stop again
  const idle = await openWork({ view: { job: null } });
  assert.ok(await idle.locator(`${shop} header .stop`).isHidden());
  assert.ok(await idle.locator(`${shop} header .newjob`).isVisible());
  await ev(idle, { type: 'saved', at: now });
  assert.ok(await idle.locator(`${shop} header .stop`).isVisible());
});

test('extend_shows_only_near_the_limit', async () => {
  const page = await openWork({ replies: { workshop_extend: null }, view: { job: { ...JOB, command_left: 61 } } });
  const ext = page.locator(`${shop} header .extend`);
  assert.ok(await ext.isHidden(), 'over a minute left');
  await ext.waitFor({ state: 'visible', timeout: 4000 });
  assert.equal(await ext.innerText(), 'Give it 10 more minutes');
  await ext.click();
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'workshop_extend'));
  assert.ok(await ext.isHidden(), 'ten more minutes: hidden again');
  await ev(page, { type: 'cmd_end', who: 'model', exit: 0, ms: 1, why: null });

  const fresh = await openWork({ view: { job: { ...JOB, command_left: null } } });
  await ev(fresh, { type: 'cmd_start', who: 'model', command: 'cargo build', cwd: '', net: false });
  await fresh.waitForTimeout(1200);
  assert.ok(await fresh.locator(`${shop} header .extend`).isHidden(), 'a new command has its ten minutes');
});

test('workshop-live screenshot', async () => {
  const terminal = [
    { type: 'cmd_start', who: 'model', command: 'cargo test', cwd: '', net: false },
    { type: 'out', who: 'model', text: '   Compiling linia-invoices v0.3.1\n    Finished `test` profile in 2.41s\n\nrunning 3 tests\ntest counts_quantity ... \x1b[31mFAILED\x1b[0m\ntest one_of_each ... ok\ntest reduced_vat ... \x1b[31mFAILED\x1b[0m\n\ntest result: FAILED. 1 passed; 2 failed\n' },
    { type: 'cmd_end', who: 'model', exit: 101, ms: 2900, why: null },
  ];
  const page = await openWork({ view: { terminal, changed: [...CHANGED, { path: 'src/render.rs', added: 6, removed: 1, binary: false, job: true, you: false }] } });
  await ev(page, { type: 'saved', at: now - 250 });
  await page.waitForSelector(row('src/parse.rs'));
  await draft(page, 'edit_file', `{"path": "src/parse.rs", "old": ${JSON.stringify(OLD)}, "new": "    lines\\n        .iter()\\n        .map(|l| {\\n            let net = l.unit_cents * i64::from(l.qty);\\n            net + l.vat.on(net)`);
  await page.waitForSelector(`${shop} .codep .car`);
  await page.mouse.move(0, 0);
  await page.waitForTimeout(300);
  await page.screenshot({ path: `${SHOTS}/workshop-live.png` });
});

// ---- the crew's column (s16 A–D) ----
const cv = `${shop} .cv`;
const ASK = { kind: 'Approve', id: 's3', what: 'Installs a package', typed: 'cargo add chrono', group: 'installs', tool: 'run',
  note: 'Adds chrono to Cargo.toml and downloads it from crates.io. The internet goes on for this one command, then off again.',
  rule: 'Asked because installs are on the risky list. Free in the sandbox would ask too, for the internet.' };
const SUMMARY = { files: [
  { path: 'src/parse.rs', added: 9, removed: 1, binary: false, job: true, you: false },
  { path: 'src/render.rs', added: 6, removed: 1, binary: false, job: true, you: true },
  { path: 'tests/totals.rs', added: 38, removed: 0, binary: false, job: true, you: false },
], added: 53, removed: 2, commands: [['cargo test', 101, 2900], ['cargo test', 0, 1700], ['cargo add chrono', 0, 1200], ['cargo test', 0, 3400]],
tests: '8 passed, none failed', ms: 460000, steps: 19 };
const ENDED = { ...JOB, running: false, summary: SUMMARY, ended: null, ended_at: now - 120 };
const COMMIT = { branch: 'main', after: '2a7c0d4', more: 0, identity: null,
  message: 'Count quantity in invoice totals\n\ntotal() added each line once. Lines are now unit price times quantity before VAT.',
  files: SUMMARY.files, mine: [{ path: 'src/render.rs', lines: [30, 41], at: now - 300, job_too: true }] };
const PLAN = { line: 'linia-invoices goes back to exactly how it was at 14:02, before Qwen3.6 started: 3 files, and main back where it was.',
  mine: [], mine_more: 0, skipped: ["target is over 200 MB and isn't copied back. cargo rebuilds it on the next run."], shell: false };
const stat = page => page.locator(`${cv} .stat3`).innerText();
const STEPS = [
  { tool: 'pen', text: 'Edited src/parse.rs', ms: 1400, failed: false, note: 'Edited src/parse.rs, +5 −1', file: null },
  { tool: 'ask', text: 'Asked to run cargo add chrono', ms: 3000, failed: false, note: 'Installs a package. You said yes', file: null },
];
const trailRows = page => page.locator(`${cv} .trail .st .t`).allInnerTexts();

test('steps_show_with_their_done_lines', async () => {
  const page = await openWork();
  assert.equal(await page.locator(`${cv} .cvh .echo`).innerText(), 'Qwen3.6');
  assert.equal(await page.locator(`${cv} .cvh .nm span`).innerText(), 'The old sheriff, at work');
  assert.equal(await page.locator(`${cv} .task`).innerText(), JOB.task);
  await piece(page, { kind: 'Words', text: 'The totals skip the quantity. ' });
  await piece(page, { kind: 'Words', text: 'I will read parse.rs first.' });
  await piece(page, { kind: 'Step', id: 's1', tool: 'fcode', text: 'Reading src/parse.rs', done_text: 'Read src/parse.rs' });
  assert.equal(await page.locator(`${cv} .plan`).innerText(), 'The totals skip the quantity. I will read parse.rs first.');
  assert.deepEqual(await trailRows(page), ['Reading src/parse.rs']);
  await piece(page, { kind: 'StepDone', id: 's1' });
  await piece(page, { kind: 'Step', id: 's2', tool: 'pen', text: 'Editing src/parse.rs', done_text: 'Edited src/parse.rs' });
  await piece(page, { kind: 'StepDone', id: 's2', note: 'Edited src/parse.rs, +5 −1' });
  await piece(page, { kind: 'Step', id: 's3', tool: 'term', text: 'Running cargo test', done_text: 'Ran cargo test' });
  await piece(page, { kind: 'StepFailed', id: 's3', text: 'cargo test: exit 101' });
  assert.deepEqual(await trailRows(page), ['Read src/parse.rs', 'Edited src/parse.rs, +5 −1', 'cargo test: exit 101']);
  assert.equal(await page.locator(`${cv} .trail .st`).nth(1).locator('.tile svg path').count() > 0, true, 'the pen icon');
  // a new turn's words replace the plan line
  await piece(page, { kind: 'Words', text: 'One test still fails.' });
  assert.equal(await page.locator(`${cv} .plan`).innerText(), 'One test still fails.');
  // the model is asked again: the words of the turn it gave up go
  await piece(page, { kind: 'Retry' });
  assert.equal(await page.locator(`${cv} .plan`).innerText(), '');
  await piece(page, { kind: 'Words', text: 'Fixed it.' });
  assert.equal(await page.locator(`${cv} .plan`).innerText(), 'Fixed it.');
});

test('a page coming back shows each step with its note', async () => {
  const page = await openWork({ view: { job: { ...JOB, steps: STEPS } } });
  assert.deepEqual(await trailRows(page), ['Edited src/parse.rs, +5 −1', 'Installs a package. You said yes']);
});

test('the running step clock pauses while a yes waits', async () => {
  const page = await openWork();
  await piece(page, { kind: 'Step', id: 's3', tool: 'term', text: 'Running cargo add chrono', done_text: 'Ran cargo add chrono' });
  await piece(page, ASK);
  const t = page.locator(`${cv} .trail .st.now time`);
  await page.waitForTimeout(200);
  const at = await t.innerText();
  await page.waitForTimeout(1200);
  assert.equal(await t.innerText(), at, 'stopped while it asks');
  await piece(page, { kind: 'StepDone', id: 's3', note: 'Ran cargo add chrono' });
});

test('approval_tile_has_what_command_reason_rule', async () => {
  const page = await openWork({ replies: { approve: null } });
  await piece(page, { kind: 'Step', id: 's3', tool: 'term', text: 'Running cargo add chrono', done_text: 'Ran cargo add chrono' });
  await piece(page, ASK);
  const tile = page.locator(`${cv} .ask`);
  assert.equal(await tile.locator('.top b').innerText(), 'Installs a package');
  assert.equal(await tile.locator('.top time').innerText(), 'asks');
  assert.equal(await tile.locator('.cmdl').innerText(), 'cargo add chrono');
  assert.equal(await tile.locator('.why').innerText(), ASK.note);
  assert.equal(await tile.locator('.rule').innerText(), ASK.rule);
  assert.deepEqual(await tile.locator('.row button').allInnerTexts(), ['Do it\nEnter', 'Not this\nEsc']);
  assert.equal(await tile.locator('.cmdl').evaluate(e => getComputedStyle(e).fontFamily.includes('Mono')), true, 'the command in the code face');
  assert.equal(await tile.evaluate(e => getComputedStyle(e).boxShadow.includes('224, 72, 61')), true, 'outlined red: it needs you');
  assert.equal(await page.locator(`${cv} .trail .st`).first().evaluate(e => getComputedStyle(e).boxShadow), 'none', 'nothing else in the column is');
  assert.equal(await page.locator(`${cv} textarea`).getAttribute('placeholder'), 'Or say what to do instead');
  // answered elsewhere (the panel): the step ends and the tile goes
  await piece(page, { kind: 'StepDone', id: 's3' });
  assert.ok(await tile.isHidden());
  assert.equal((await calls(page, 'approve')).length, 0, 'never answered on its own');
});

test('an always-ask tile says its own yes, stays red and never takes Enter', async () => {
  const page = await openWork({ replies: { approve: null } });
  await piece(page, { kind: 'Step', id: 's3', tool: 'compass', text: 'Clicking "Send"', done_text: 'Clicked "Send"' });
  await piece(page, { kind: 'Approve', id: 's3', what: 'This sends something from your Linia account.', group: 'always', yes: 'Send it',
    rule: 'Asked because sending is never skipped.', tool: 'click' });
  const tile = page.locator(`${cv} .ask`);
  assert.deepEqual(await tile.locator('.row button').allInnerTexts(), ['Send it', 'Not this\nEsc']);
  assert.equal(await tile.evaluate(e => getComputedStyle(e).boxShadow.includes('224, 72, 61')), true, 'red while it waits');
  // the keys on the tile itself: Enter, however long after, is never a yes
  await tile.locator('.top b').click();
  await page.waitForTimeout(600);
  await page.keyboard.press('Enter');
  await page.waitForTimeout(100);
  assert.equal((await calls(page, 'approve')).length, 0);
  // a click is
  await tile.locator('button:text("Send it")').click();
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'approve'));
  assert.deepEqual(await calls(page, 'approve'), [{ id: 's3', yes: true }]);
});

test('the tile goes and the clock runs again once the yes arrives, while the command still runs', async () => {
  const page = await openWork({ replies: { approve: null } });
  await piece(page, { kind: 'Turn', n: 3, of: 60, secs: 40, of_secs: 1800, used: 12 });
  await piece(page, { kind: 'Step', id: 's3', tool: 'term', text: 'Running cargo add chrono', done_text: 'Ran cargo add chrono' });
  await piece(page, ASK);
  const tile = page.locator(`${cv} .ask`);
  assert.ok(await tile.isVisible());
  assert.equal(await stat(page).then(s => s.includes('The clock stops while it asks')), true);
  // the yes came (here or in the panel); the command runs on for minutes
  await piece(page, { kind: 'Answered', id: 's3' });
  assert.ok(await tile.isHidden(), 'nothing red is left waiting');
  assert.equal(await stat(page).then(s => s.includes('The clock stops while it asks')), false);
  assert.notEqual(await page.locator(`${cv} textarea`).getAttribute('placeholder'), 'Or say what to do instead');
  const time = page.locator(`${cv} .cvh time`);
  const at = await time.innerText();
  await page.waitForTimeout(1200);
  assert.notEqual(await time.innerText(), at, 'the job clock goes on');
  // another step's answer leaves a tile alone
  await piece(page, { ...ASK, id: 's4' });
  await piece(page, { kind: 'Answered', id: 's9' });
  assert.ok(await tile.isVisible());
});

test('a waiting yes is announced to a screen reader and cleared when its step ends', async () => {
  const page = await openWork({ replies: { approve: null } });
  const live = page.locator(`${cv} .hidden[aria-live="polite"]`);
  assert.equal(await live.count(), 1);
  assert.equal(await live.textContent(), '');
  await piece(page, { kind: 'Step', id: 's3', tool: 'term', text: 'Running cargo add chrono', done_text: 'Ran cargo add chrono' });
  await piece(page, ASK);
  assert.equal(await live.textContent(), 'Qwen3.6 asks: Installs a package. Do it or Not this is in the column.');
  // another step's end leaves it
  await piece(page, { kind: 'StepDone', id: 's9' });
  assert.equal(await live.textContent(), 'Qwen3.6 asks: Installs a package. Do it or Not this is in the column.');
  await piece(page, { kind: 'StepDone', id: 's3' });
  assert.equal(await live.textContent(), '');
  await piece(page, { ...ASK, id: 's4' });
  await piece(page, { kind: 'StepFailed', id: 's4', text: 'Stopped' });
  assert.equal(await live.textContent(), '');
});

test('enter_says_yes_esc_says_no', async () => {
  const page = await openWork({ replies: { approve: null } });
  // the keys sit in the empty terminal line: a habitual Enter never answers a tile nobody read
  const input = page.locator(`${term} .tin input`);
  await input.focus();
  await piece(page, ASK);
  const tile = page.locator(`${cv} .ask`);
  assert.ok(await focused(input), 'the tile takes no keys from a field');
  await page.keyboard.press('Enter');
  await page.waitForTimeout(600);
  await page.keyboard.press('Enter');
  await page.waitForTimeout(100);
  assert.equal((await calls(page, 'approve')).length, 0);
  // the person moves to it: Tab reaches Do it, and Enter there says yes
  await page.keyboard.press('Tab');
  assert.ok(await focused(tile.locator('button:text("Do it")')));
  await page.keyboard.press('Enter');
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'approve'));
  assert.deepEqual(await calls(page, 'approve'), [{ id: 's3', yes: true }]);
  await page.keyboard.press('Enter');
  assert.equal((await calls(page, 'approve')).length, 1, 'once');
  await piece(page, { kind: 'StepDone', id: 's3' });
  // a click on the tile gives it the keys; a fresh Enter a moment later says yes
  await piece(page, { ...ASK, id: 's4' });
  await tile.locator('.top b').click();
  assert.ok(await focused(tile));
  await page.keyboard.press('Enter');
  assert.equal((await calls(page, 'approve')).length, 1, 'not as it gets the keys');
  await page.waitForTimeout(600);
  await page.keyboard.press('Enter');
  await page.waitForFunction(() => window.__calls.filter(c => c[0] === 'approve').length === 2);
  assert.deepEqual((await calls(page, 'approve')).at(-1), { id: 's4', yes: true });
  await piece(page, { kind: 'StepDone', id: 's4' });
  await piece(page, { ...ASK, id: 's5' });
  await tile.locator('.top b').click();
  await page.keyboard.press('Escape');
  await page.waitForFunction(() => window.__calls.filter(c => c[0] === 'approve').length === 3);
  assert.deepEqual((await calls(page, 'approve')).at(-1), { id: 's5', yes: false }, 'a card answers only its own step');
});

test('steer_while_asking_calls_workshop_steer', async () => {
  const page = await openWork({ replies: { workshop_steer: null } });
  await piece(page, ASK);
  const field = page.locator(`${cv} textarea`);
  await field.fill('Use the time crate, not chrono.');
  await field.press('Enter');
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'workshop_steer'));
  assert.deepEqual(await calls(page, 'workshop_steer'), [{ text: 'Use the time crate, not chrono.' }]);
  assert.equal((await calls(page, 'approve')).length, 0, 'the backend says no for it');
  assert.equal(await field.inputValue(), '');
  assert.ok(await focused(field));
  await reply(page, 'workshop_steer', { error: 'That job has ended.' });
  await field.fill('more');
  await field.press('Enter');
  await page.waitForSelector(`${cv} .said:text("That job has ended.")`);
  assert.equal(await field.inputValue(), 'more', 'kept to try again');
});

test('turn_line_and_clock_pause', async () => {
  const page = await openWork();
  await piece(page, { kind: 'Turn', n: 11, of: 60, secs: 348, of_secs: 1800, used: 42 });
  assert.equal(await stat(page), 'Turn 11 of 60, 5 min of 30\nMemory for this job 42% used');
  const time = page.locator(`${cv} .cvh time`);
  assert.equal(await time.innerText(), '5:48');
  assert.equal(await time.evaluate(e => getComputedStyle(e).color), 'rgb(224, 72, 61)', 'red while live');
  await page.waitForFunction(() => document.querySelector('.workshop-page .cv .cvh time').textContent === '5:49', null, { timeout: 2500 });
  await piece(page, ASK);
  assert.equal(await stat(page), 'Turn 11 of 60, 5 min of 30\nThe clock stops while it asks');
  const stopped = await time.innerText();
  await page.waitForTimeout(1300);
  assert.equal(await time.innerText(), stopped, 'the clock stops while it asks');
  await piece(page, { kind: 'StepDone', id: 's3' });
  assert.equal(await stat(page), 'Turn 11 of 60, 5 min of 30\nMemory for this job 42% used');
});

test('summary_lists_files_commands_tests_and_four_ways_out', async () => {
  const page = await openWork({ replies: { workshop_keep: null, workshop_go_on: 'Qwen3.6-35B-A3B-Q4_K_M' } });
  await piece(page, { kind: 'Step', id: 's1', tool: 'pen', text: 'Editing src/parse.rs', done_text: 'Edited src/parse.rs' });
  await piece(page, { kind: 'StepDone', id: 's1' });
  // a command the person said yes to says so in the summary
  await piece(page, { kind: 'Step', id: 's2', tool: 'term', text: 'Running cargo add chrono', done_text: 'Ran cargo add chrono' });
  await piece(page, { ...ASK, id: 's2' });
  await piece(page, { kind: 'StepDone', id: 's2' });
  await piece(page, { kind: 'Words', text: 'Totals now multiply by quantity before VAT.' });
  await ev(page, { type: 'ended', summary: SUMMARY });
  assert.equal(await page.locator(`${cv} .cvh .nm span`).innerText(), 'The old sheriff, done');
  assert.equal(await page.locator(`${cv} .cvh time`).innerText(), '7:40');
  assert.equal(await page.locator(`${cv} button.done`).innerText(), 'Worked 7 min 40 s, 19 steps');
  assert.ok(await page.locator(`${cv} .trail`).isHidden(), 'the trail folds');
  assert.equal(await page.locator(`${cv} .plan`).innerText(), 'Totals now multiply by quantity before VAT.');
  const sum = page.locator(`${cv} .sum`);
  assert.deepEqual(await sum.locator('h5').allInnerTexts(), ['Files changed\n+53 −2', 'Commands', 'Tests']);
  assert.deepEqual(await sum.locator('.cf').allInnerTexts(), ['src/parse.rs\n+9 −1', 'src/render.rs you too\n+6 −1', 'tests/totals.rs\n+38']);
  assert.deepEqual(await sum.locator('.ln2').allInnerTexts(), ['cargo test, 3 runs\nlast exit 0', 'cargo add chrono\nyou said yes', '8 passed, none failed']);
  assert.deepEqual(await page.locator(`${cv} .ends button`).allInnerTexts(), ['Keep', 'Undo this job', 'Commit', 'Go on']);
  assert.match(await stat(page), /^Ended \d{2}:\d{2}, nothing kept or undone yet$/);
  assert.equal(await page.locator(`${cv} textarea`).getAttribute('placeholder'), 'Ask about it, or give it more');
  await page.click(`${cv} .ends button:text("Go on")`);
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'workshop_go_on'));
  assert.equal((await calls(page, 'workshop_go_on'))[0].text, 'Go on.');
  await page.click(`${cv} .ends button:text("Keep")`);
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'workshop_keep'));
  assert.deepEqual(await calls(page, 'workshop_keep'), [{ project: 'a1' }]);
  await page.waitForFunction(() => document.querySelector('.workshop-page .cv .stat3').innerText.startsWith('Kept'));
  assert.deepEqual(await page.locator(`${cv} .ends button:visible`).allInnerTexts(), ['Undo this job', 'Commit', 'Go on'], 'no Keep twice');
  // a page coming back to the ended job sees the same
  const back = await openWork({ view: { job: { ...ENDED, steps: STEPS } } });
  assert.equal(await back.locator(`${cv} button.done`).innerText(), 'Worked 7 min 40 s, 19 steps');
  assert.deepEqual(await back.locator(`${cv} .sum .ln2`).allInnerTexts(), ['cargo test, 3 runs\nlast exit 0', 'cargo add chrono\nyou said yes', '8 passed, none failed'], 'from the approval steps');
  assert.equal(await stat(back), `Ended ${hhmm(now - 120)}, nothing kept or undone yet`);
  const committed = await openWork({ view: { job: { ...ENDED, ended: { state: 'committed', hash: '9c1f2e0', message: 'x' } } } });
  assert.equal(await stat(committed), 'Committed 9c1f2e0');
  assert.deepEqual(await committed.locator(`${cv} .ends button:visible`).allInnerTexts(), ['Undo this job', 'Go on']);
});

test('a job that changed nothing offers no Commit or Undo, and a long list says how many more', async () => {
  const empty = { ...SUMMARY, files: [], added: 0, removed: 0, moved: false };
  const page = await openWork({ view: { job: { ...ENDED, summary: empty } } });
  assert.deepEqual(await page.locator(`${cv} .ends button:visible`).allInnerTexts(), ['Keep', 'Go on']);
  // it only committed: the files match, but Undo puts the branch back
  const moved = await openWork({ view: { job: { ...ENDED, summary: { ...empty, moved: true } } } });
  assert.deepEqual(await moved.locator(`${cv} .ends button:visible`).allInnerTexts(), ['Keep', 'Undo this job', 'Go on']);
  const many = Array.from({ length: 60 }, (_, i) => ({ path: `src/f${i}.rs`, added: 1, removed: 0, binary: false, job: true, you: false }));
  const big = await openWork({ view: { job: { ...ENDED, summary: { ...SUMMARY, files: many, more_files: 1940 } } } });
  assert.equal(await big.locator(`${cv} .sum .ln2`).first().innerText(), 'and 1950 more');
});

test('commit_sheet_unticks_your_files_and_sends_only_ticked', async () => {
  const page = await openWork({ view: { job: ENDED }, replies: { workshop_commit_plan: COMMIT, workshop_commit: '9c1f2e0' } });
  await page.click(`${cv} .ends button:text("Commit")`);
  const sheet = page.locator('dialog.shop-sheet.commit');
  await sheet.waitFor();
  assert.equal(await sheet.locator('h3').innerText(), 'Commit to main');
  assert.equal(await sheet.locator('.sub').innerText(), 'Exactly the files this job changed, whole files. Nothing is pushed anywhere.');
  assert.equal(await sheet.locator('.lab2').first().innerText(), 'Message, drafted by Qwen3.6. Change anything.');
  const msg = sheet.locator('textarea');
  assert.equal(await msg.inputValue(), COMMIT.message);
  assert.ok(await focused(msg));
  assert.deepEqual(await sheet.locator('.ck input').evaluateAll(b => b.map(x => x.checked)), [true, false, true]);
  assert.equal(await sheet.locator('.ck.you .ylab').innerText(), 'You changed this too');
  assert.equal(await sheet.locator('.ck.you small').innerText(), `You edited lines 30 to 41 at ${hhmm(now - 300)}. Tick it to commit your edit along with the job's.`);
  assert.equal(await sheet.locator('.lab2').nth(1).innerText(), 'Files\n2 of 3 ticked');
  assert.equal(await sheet.locator('.sfoot').innerText(), 'On main, after 2a7c0d4\nCancel\nCommit 2 files');
  await sheet.locator('.ck input').nth(0).uncheck();
  assert.equal(await sheet.locator('.sfoot .b-primary').innerText(), 'Commit 1 file');
  // nothing ticked, or no words: the button goes and one line says why
  await sheet.locator('.ck input').nth(2).uncheck();
  assert.equal(await sheet.locator('.sfoot .why').innerText(), 'Tick a file to commit.');
  assert.equal(await sheet.locator('.sfoot .b-primary').count(), 0);
  await sheet.locator('.ck input').nth(2).check();
  await msg.fill('  ');
  assert.equal(await sheet.locator('.sfoot .why').innerText(), 'Write a message first.');
  await msg.fill('Count quantity in totals');
  await sheet.locator('.sfoot .b-primary').click();
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'workshop_commit'));
  assert.deepEqual(await calls(page, 'workshop_commit'), [{ project: 'a1', paths: ['tests/totals.rs'], message: 'Count quantity in totals' }], 'only the ticked, with the person\'s words');
  await page.waitForFunction(() => !document.querySelector('dialog.shop-sheet'));
  assert.equal(await stat(page), 'Committed 9c1f2e0');
});

test('commit_without_a_name_says_how_and_has_no_button', async () => {
  const how = 'Git does not know your name yet. In your own terminal run git config --global user.name "Your Name" and user.email, then try again.';
  const page = await openWork({ view: { job: ENDED }, replies: { workshop_commit_plan: { ...COMMIT, identity: how } } });
  await page.click(`${cv} .ends button:text("Commit")`);
  const sheet = page.locator('dialog.shop-sheet.commit');
  await sheet.waitFor();
  assert.equal(await sheet.locator('.sfoot .why').innerText(), how);
  assert.equal(await sheet.locator('.sfoot .b-primary').count(), 0, 'no Commit button that cannot work');
  await sheet.locator('.sfoot button:text("Cancel")').click();
  await page.waitForFunction(() => !document.querySelector('dialog.shop-sheet'));
  assert.ok(await focused(page.locator(`${cv} .ends button:text("Commit")`)), 'the keys come back');
  assert.equal((await calls(page, 'workshop_commit')).length, 0);
});

test('undo_asks_once_only_when_you_edited', async () => {
  const restored = { files: 3, kept_as_left: [], skipped: [] };
  const page = await openWork({ view: { job: ENDED }, replies: { workshop_undo_plan: PLAN, workshop_undo: restored } });
  await page.click(`${cv} .ends button:text("Undo this job")`);
  let dlg = page.locator('dialog.shop-sheet.undo');
  await dlg.waitFor();
  assert.equal(await dlg.locator('h3').innerText(), 'Undo this job?');
  assert.equal(await dlg.locator('p').first().innerText(), PLAN.line);
  assert.equal(await dlg.locator('.yrow').count(), 0);
  assert.deepEqual(await dlg.locator('.note2 span').allInnerTexts(), [PLAN.skipped[0], "The job's version is kept in Sessions, so this can be redone."]);
  assert.deepEqual(await dlg.locator('.sfoot button').allInnerTexts(), ['Cancel', 'Undo this job']);
  await dlg.locator('.sfoot button:text("Undo this job")').click();
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'workshop_undo'));
  assert.deepEqual(await calls(page, 'workshop_undo'), [{ project: 'a1', keepMine: true, shell: false }], 'asked once');
  await page.waitForFunction(() => !document.querySelector('dialog.shop-sheet'));
  assert.equal(await stat(page), 'Undone');
  assert.equal(await page.locator(`${cv} .ends button:visible`).count(), 0, 'nothing left that works on an undone job');
  assert.equal(await page.locator(`${cv} textarea`).getAttribute('placeholder'), 'Undone. Redo it from Sessions, or start a New job');

  // edited too: the two honest answers, a See for the edit, and the shell warned about
  const mine = { ...PLAN, shell: true, mine: [{ path: 'src/render.rs', lines: [30, 41], at: now - 300, job_too: true }] };
  const two = await openWork({ view: { job: ENDED }, replies: { workshop_undo_plan: mine, workshop_undo: restored } });
  await two.click(`${cv} .ends button:text("Undo this job")`);
  dlg = two.locator('dialog.shop-sheet.undo');
  await dlg.waitFor();
  assert.ok((await dlg.innerText()).includes('Your shell in the terminal stops first, and whatever runs in it ends.'));
  assert.ok((await dlg.innerText()).includes('You changed a file while the job ran:'));
  assert.equal(await dlg.locator('.yrow').innerText(), `src/render.rs\nLines 30 to 41, at ${hhmm(now - 300)}. The job changed it too.\nSee`);
  assert.deepEqual(await dlg.locator('.sfoot button').allInnerTexts(), ['Cancel', 'Undo mine too', 'Keep mine']);
  await dlg.locator('.sfoot button:text("Undo mine too")').click();
  await two.waitForFunction(() => window.__calls.some(c => c[0] === 'workshop_undo'));
  assert.deepEqual(await calls(two, 'workshop_undo'), [{ project: 'a1', keepMine: false, shell: true }]);

  // a shell started after the dialog opened: the Undo is refused, the dialog warns, the next press goes
  const since = 'Your shell started after you opened this. Undo stops it first, and whatever runs in it ends.';
  const late = await openWork({ view: { job: ENDED }, replies: { workshop_undo_plan: PLAN, workshop_undo: { error: since } } });
  await late.click(`${cv} .ends button:text("Undo this job")`);
  dlg = late.locator('dialog.shop-sheet.undo');
  await dlg.waitFor();
  await reply(late, 'workshop_undo_plan', { ...PLAN, shell: true });
  await dlg.locator('.sfoot button:text("Undo this job")').click();
  await dlg.locator('p.warn:text("Your shell in the terminal stops first, and whatever runs in it ends.")').waitFor();
  assert.equal(await dlg.locator('.said').innerText(), since);
  await reply(late, 'workshop_undo', restored);
  await dlg.locator('.sfoot button:text("Undo this job")').click();
  await late.waitForFunction(() => window.__calls.filter(c => c[0] === 'workshop_undo').length === 2);
  assert.deepEqual((await calls(late, 'workshop_undo')).at(-1), { project: 'a1', keepMine: true, shell: true });

  // See opens the edit's diff
  const see = await openWork({ view: { job: ENDED }, replies: { workshop_undo_plan: { ...mine, mine: [{ ...mine.mine[0], path: 'src/parse.rs' }] } } });
  await see.click(`${cv} .ends button:text("Undo this job")`);
  await see.locator('dialog.shop-sheet.undo .yrow button').click();
  await see.waitForFunction(() => window.__calls.some(c => c[0] === 'workshop_diff' && c[1].path === 'src/parse.rs'));
  await see.waitForFunction(() => !document.querySelector('dialog.shop-sheet'));
  assert.equal((await calls(see, 'workshop_undo')).length, 0, 'looking undoes nothing');
});

test('keep_mine_conflict_is_said', async () => {
  const mine = { ...PLAN, mine: [{ path: 'src/render.rs', lines: [30, 41], at: now - 300, job_too: true }] };
  const page = await openWork({ view: { job: ENDED }, replies: { workshop_undo_plan: mine, workshop_undo: { files: 3, kept_as_left: ['src/render.rs'], skipped: [] } } });
  await page.click(`${cv} .ends button:text("Undo this job")`);
  await page.locator('dialog.shop-sheet.undo .sfoot button:text("Keep mine")').click();
  await page.waitForFunction(() => window.__calls.some(c => c[0] === 'workshop_undo'));
  assert.deepEqual(await calls(page, 'workshop_undo'), [{ project: 'a1', keepMine: true, shell: false }]);
  await page.waitForSelector(`${cv} .left span`);
  assert.equal(await page.locator(`${cv} .left span`).innerText(), "src/render.rs kept as you left it: your edit and the job's touch the same lines.");
});

test('model_words_are_text', async () => {
  const bad = '<img src=x onerror="window.__pwned=1">';
  const page = await openWork({ view: { job: { ...JOB, task: bad } }, replies: { workshop_commit_plan: { ...COMMIT, message: bad, files: [{ ...SUMMARY.files[0], path: bad }] } } });
  await piece(page, { kind: 'Words', text: bad });
  await piece(page, { kind: 'Step', id: 's1', tool: 'pen', text: bad, done_text: bad });
  await piece(page, { kind: 'StepDone', id: 's1', note: bad });
  await piece(page, { ...ASK, id: 's2', what: bad, typed: bad, note: bad, rule: bad });
  assert.equal(await page.locator(`${cv} .plan`).innerText(), bad);
  assert.equal(await page.locator(`${cv} .ask .cmdl`).innerText(), bad);
  await piece(page, { kind: 'StepFailed', id: 's2', text: bad });
  await ev(page, { type: 'ended', summary: { ...SUMMARY, files: [{ ...SUMMARY.files[0], path: bad }], commands: [[bad, 0, 1]], tests: bad } });
  await page.click(`${cv} .ends button:text("Commit")`);
  await page.locator('dialog.shop-sheet.commit').waitFor();
  assert.equal(await page.locator('dialog.shop-sheet textarea').inputValue(), bad);
  assert.equal(await page.locator('img[src="x"]').count(), 0);
  assert.equal(await page.evaluate(() => window.__pwned), undefined);
});

test('workshop-ask screenshot', async () => {
  const page = await openWork({ view: { terminal: [
    { type: 'cmd_start', who: 'model', command: 'cargo test', cwd: '', net: false, limit: 600 },
    { type: 'out', who: 'model', text: 'running 3 tests\ntest counts_quantity ... ok\ntest one_of_each ... ok\ntest reduced_vat ... ok\n\ntest result: ok. 3 passed; 0 failed\n' },
    { type: 'cmd_end', who: 'model', exit: 0, ms: 1700, why: null },
  ] } });
  await piece(page, { kind: 'Turn', n: 11, of: 60, secs: 348, of_secs: 1800, used: 42 });
  for (const [id, tool, text, note] of [['s1', 'pen', 'Editing src/parse.rs', 'Edited src/parse.rs, +5 −1'], ['s2', 'term', 'Running cargo test', 'Ran cargo test, 3 passed'], ['s3', 'search', 'Looking for issued', 'Looked for issued, 2 places']]) {
    await piece(page, { kind: 'Step', id, tool, text, done_text: text });
    await piece(page, { kind: 'StepDone', id, note });
  }
  await piece(page, { kind: 'Words', text: 'Totals fixed. The date row in the files reads like 2026-03-14, and nothing here parses dates yet. chrono is the usual crate for it.' });
  await piece(page, { kind: 'Step', id: 's4', tool: 'term', text: 'Running cargo add chrono', done_text: 'Ran cargo add chrono' });
  await piece(page, { ...ASK, id: 's4' });
  await ev(page, { type: 'waiting', command: 'cargo add chrono' });
  await page.mouse.move(0, 0);
  await page.waitForTimeout(300);
  await page.screenshot({ path: `${SHOTS}/workshop-ask.png` });
});

test('workshop-commit and workshop-undo screenshots', async () => {
  const page = await openWork({ view: { job: ENDED }, replies: { workshop_commit_plan: COMMIT, workshop_undo_plan: { ...PLAN, mine: COMMIT.mine } } });
  await page.click(`${cv} .ends button:text("Commit")`);
  await page.locator('dialog.shop-sheet.commit').waitFor();
  await page.mouse.move(0, 0);
  await page.waitForTimeout(300);
  await page.screenshot({ path: `${SHOTS}/workshop-commit.png` });
  await page.keyboard.press('Escape');
  await page.click(`${cv} .ends button:text("Undo this job")`);
  await page.locator('dialog.shop-sheet.undo').waitFor();
  await page.mouse.move(0, 0);
  await page.waitForTimeout(300);
  await page.screenshot({ path: `${SHOTS}/workshop-undo.png` });
});
