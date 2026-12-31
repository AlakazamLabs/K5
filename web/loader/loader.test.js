/**
 * Unit tests for edge loader version rules (no browser / Caddy needed).
 *
 * Run:  bun test web/loader/loader.test.js
 *   or: node --test web/loader/loader.test.js  (Node 18+)
 */
'use strict';

const { describe, it } = require('node:test');
const assert = require('node:assert/strict');
const {
  isValidVersion,
  parseSemver,
  compareSemverCore,
  isAtLeast,
  isBefore,
  pickVersionField,
  acceptVersion,
  isPublicView,
  pickPointerVersion,
  resolveVersion,
  carriedSuffix,
  missingPage,
  boot,
  MIN_SUPPORT_VERSION,
} = require('./loader.js');

// PRD boot-status-ghost §3.1 — a server in ghost mode answers a signed-out
// browser without `version`; the loader takes /app/current.json instead.
describe('boot-status views', () => {
  function stubBootStatus(body) {
    const prev = globalThis.fetch;
    const urls = [];
    globalThis.fetch = async (url) => {
      urls.push(url);
      if (url === '/boot-status') return { ok: true, status: 200, json: async () => body };
      throw new Error('unexpected fetch ' + url);
    };
    return { urls, restore: () => { globalThis.fetch = prev; } };
  }

  it('isPublicView only for view:"public"', () => {
    assert.equal(isPublicView({ view: 'public', phase: 'ready' }), true);
    assert.equal(isPublicView({ view: 'compat', version: '0.46.3' }), false);
    assert.equal(isPublicView({ version: '0.46.2' }), false);
    assert.equal(isPublicView(null), false);
  });

  it('pickPointerVersion checks the protocol range', () => {
    const st = { view: 'public', protocol: 1, protocolMin: 1 };
    assert.deepEqual(pickPointerVersion(st, { version: '0.46.3', protocol: 1 }), { ok: true, version: '0.46.3' });
    assert.equal(pickPointerVersion({ ...st, protocol: 3, protocolMin: 2 }, { version: '0.46.3', protocol: 1 }).reason, 'below_floor');
    assert.equal(pickPointerVersion(st, null).reason, 'boot_parse');
    assert.equal(pickPointerVersion(st, { protocol: 1 }).reason, 'boot_parse');
  });

  it('a compat / full / old body keeps the version path (no pointer fetch)', async () => {
    for (const body of [
      { view: 'compat', phase: 'ready', version: '0.46.3' },
      { view: 'full', phase: 'ready', version: '0.46.3' },
      { phase: 'ready', version: '0.46.2' },
    ]) {
      const s = stubBootStatus(body);
      try {
        const v = await resolveVersion({
          override: null,
          fetchCurrentPointer: async () => { throw new Error('pointer must not be read'); },
        });
        assert.equal(v, body.version);
        assert.deepEqual(s.urls, ['/boot-status']);
      } finally {
        s.restore();
      }
    }
  });

  it('a public body loads the published current bundle', async () => {
    const s = stubBootStatus({ view: 'public', phase: 'ready', protocol: 1, protocolMin: 1, instanceId: 'x' });
    try {
      const v = await resolveVersion({ override: null, fetchCurrentPointer: async () => ({ version: '0.46.3', protocol: 1 }) });
      assert.equal(v, '0.46.3');
    } finally {
      s.restore();
    }
  });

  it('a public body with no pointer / a bad pointer fails loudly, never loads junk', async () => {
    const s = stubBootStatus({ view: 'public', phase: 'ready', protocol: 1, protocolMin: 1, instanceId: 'x' });
    try {
      await assert.rejects(
        resolveVersion({ override: null, fetchCurrentPointer: async () => ({ version: '../evil', protocol: 1 }) }),
        (e) => e.code === 'malformed',
      );
      await assert.rejects(
        resolveVersion({ override: null, fetchCurrentPointer: async () => ({ version: '0.46.3', protocol: 9 }) }),
        (e) => e.code === 'below_floor',
      );
      await assert.rejects(
        resolveVersion({ override: null, fetchCurrentPointer: async () => null }),
        (e) => e.code === 'boot_parse',
      );
    } finally {
      s.restore();
    }
  });
});

describe('isValidVersion', () => {
  it('accepts plain and pre-release semver-ish', () => {
    assert.equal(isValidVersion('0.40.53'), true);
    assert.equal(isValidVersion('1.0.0'), true);
    assert.equal(isValidVersion('0.40.53-rc.1'), true);
    assert.equal(isValidVersion('10.2.3+build.9'), true);
  });

  it('rejects empty / non-string', () => {
    assert.equal(isValidVersion(''), false);
    assert.equal(isValidVersion('   '), false);
    assert.equal(isValidVersion(null), false);
    assert.equal(isValidVersion(undefined), false);
    assert.equal(isValidVersion(40), false);
  });

  it('rejects path injection and traversal', () => {
    assert.equal(isValidVersion('../etc/passwd'), false);
    assert.equal(isValidVersion('0.40.53/../0.1.0'), false);
    assert.equal(isValidVersion('0.40.53/evil'), false);
    assert.equal(isValidVersion('..'), false);
    assert.equal(isValidVersion('0.40.53\\x'), false);
    assert.equal(isValidVersion('%2e%2e'), false);
    assert.equal(isValidVersion('/0.40.53'), false);
  });

  it('rejects other malformed tokens', () => {
    assert.equal(isValidVersion('v0.40.53'), false);
    assert.equal(isValidVersion('0.40'), false);
    assert.equal(isValidVersion('latest'), false);
    assert.equal(isValidVersion('0.40.53 script'), false);
  });
});

describe('compareSemverCore / isAtLeast', () => {
  it('orders major.minor.patch', () => {
    assert.equal(compareSemverCore('0.40.53', '0.40.52'), 1);
    assert.equal(compareSemverCore('0.40.0', '0.40.0'), 0);
    assert.equal(compareSemverCore('0.39.99', '0.40.0'), -1);
    assert.equal(compareSemverCore('1.0.0', '0.99.99'), 1);
  });

  it('support floor accepts current and rejects below', () => {
    assert.equal(isAtLeast('0.40.0', MIN_SUPPORT_VERSION), true);
    assert.equal(isAtLeast('0.40.53', MIN_SUPPORT_VERSION), true);
    assert.equal(isAtLeast('0.39.9', MIN_SUPPORT_VERSION), false);
  });
});

describe('pickVersionField', () => {
  it('prefers webClientVersion when non-empty', () => {
    assert.equal(
      pickVersionField({ version: '0.40.1', webClientVersion: '0.40.53' }),
      '0.40.53',
    );
  });

  it('falls back to version', () => {
    assert.equal(pickVersionField({ version: '0.40.53' }), '0.40.53');
    assert.equal(pickVersionField({ version: '0.40.53', webClientVersion: '' }), '0.40.53');
  });

  it('returns null when neither is usable', () => {
    assert.equal(pickVersionField({}), null);
    assert.equal(pickVersionField(null), null);
    assert.equal(pickVersionField({ webClientVersion: '  ' }), null);
  });
});

describe('acceptVersion', () => {
  it('ok for supported versions', () => {
    const r = acceptVersion('0.40.53');
    assert.equal(r.ok, true);
    assert.equal(r.version, '0.40.53');
  });

  it('malformed for injection / empty', () => {
    assert.equal(acceptVersion('').ok, false);
    assert.equal(acceptVersion('../x').reason, 'malformed');
    assert.equal(acceptVersion('latest').reason, 'malformed');
  });

  it('below_floor for old daemons', () => {
    const r = acceptVersion('0.30.0');
    assert.equal(r.ok, false);
    assert.equal(r.reason, 'below_floor');
  });
});

describe('parseSemver', () => {
  it('parses core + suffix', () => {
    assert.deepEqual(parseSemver('0.40.53-rc.1'), {
      major: 0,
      minor: 40,
      patch: 53,
      pre: '-rc.1',
    });
  });
});

describe('carriedSuffix', () => {
  it('keeps the query (minus v) and the hash for the bundle', () => {
    assert.equal(carriedSuffix('?v=0.46.18&x=1', '#ticket=abc'), '?x=1#ticket=abc');
    assert.equal(carriedSuffix('?v=0.46.18', '#home'), '#home');
    assert.equal(carriedSuffix('', ''), '');
    assert.equal(carriedSuffix('?x=1', '#'), '?x=1');
  });
});

// 12-09 field finding: a 502 from the edge read "Network error reaching
// /boot-status". An HTTP error is the server answering; only a failed
// connection or a timeout is a network error.
describe('boot-status failures', () => {
  async function failureFor(fetchImpl) {
    const prev = globalThis.fetch;
    globalThis.fetch = fetchImpl;
    try {
      await resolveVersion({ override: null, bootTimeoutMs: 1000 });
    } catch (e) {
      return e;
    } finally {
      globalThis.fetch = prev;
    }
    throw new Error('resolveVersion resolved; it should have failed');
  }

  it('an HTTP 502 says the server answered 502, with a plain hint, never "Network error"', async () => {
    const e = await failureFor(async () => ({ ok: false, status: 502, json: async () => ({}) }));
    assert.equal(e.code, 'boot_http');
    assert.equal(e.status, 502);
    assert.equal(e.message, 'The server answered 502 Bad Gateway for /boot-status.');
    assert.match(e.hint, /restarting, offline, or its tunnel may be down/);
    assert.doesNotMatch(e.message, /Network error/);
  });

  it('other statuses name the status and get their own hint', async () => {
    const e404 = await failureFor(async () => ({ ok: false, status: 404 }));
    assert.equal(e404.code, 'boot_http');
    assert.equal(e404.message, 'The server answered 404 Not Found for /boot-status.');
    assert.match(e404.hint, /no server behind it/);
    const e500 = await failureFor(async () => ({ ok: false, status: 500 }));
    assert.equal(e500.message, 'The server answered 500 Internal Server Error for /boot-status.');
    assert.match(e500.hint, /had a problem answering/);
    const e418 = await failureFor(async () => ({ ok: false, status: 418 }));
    assert.equal(e418.message, 'The server answered 418 for /boot-status.');
    assert.match(e418.hint, /Reload the page/);
  });

  it('a failed connection is still "Network error"', async () => {
    const e = await failureFor(async () => {
      throw new TypeError('Failed to fetch');
    });
    assert.equal(e.code, 'boot_network');
    assert.equal(e.message, 'Network error reaching /boot-status.');
    assert.equal(e.hint, undefined);
  });

  it('a timeout says it timed out', async () => {
    const e = await failureFor(async () => {
      const t = new Error('signal timed out');
      t.name = 'TimeoutError';
      throw t;
    });
    assert.equal(e.code, 'boot_network');
    assert.equal(e.message, 'Timed out waiting for /boot-status.');
  });

  it('a 200 that is not JSON is a parse error, not a network error', async () => {
    const e = await failureFor(async () => ({
      ok: true,
      status: 200,
      json: async () => JSON.parse('<html>'),
    }));
    assert.equal(e.code, 'boot_parse');
    assert.equal(e.message, 'The server answered /boot-status, but not with JSON.');
  });
});

// The page at / with stand-ins for the document, the address and the server.
describe('a version whose web page is not here', () => {
  /** `during(page)` runs while the stand-ins are in place. */
  async function open({ search = '', hash = '', version = '0.47.8', head, current, boot: answer, during }) {
    const els = {};
    for (const id of ['status', 'title', 'detail', 'hint', 'spin', 'next']) {
      const classes = new Set();
      els[id] = {
        textContent: '', className: '', onclick: null,
        classList: { add: (c) => classes.add(c), remove: (c) => classes.delete(c) },
        hidden: () => classes.has('hidden'),
      };
    }
    const page = { els, went: [], reloads: 0, heads: 0, head, seen: [], timers: [] };
    const text = () => [els.title, els.detail, els.hint, els.next].map((e) => e.textContent).join(' | ');
    for (const e of [els.title, els.detail, els.hint, els.next]) {
      let v = '';
      Object.defineProperty(e, 'textContent', { get: () => v, set: (x) => { v = x; page.seen.push(x); } });
    }
    const stubs = {
      document: { getElementById: (id) => els[id], title: '', visibilityState: 'visible' },
      location: { hostname: 'zoe.example.test', search, hash, replace: (to) => page.went.push(to), reload: () => { page.reloads++; } },
      setTimeout: (fn, ms) => { page.timers.push({ fn, ms }); return 0; },
      fetch: async (url) => {
        if (url === '/boot-status') return { ok: true, status: 200, json: async () => answer ?? { version } };
        if (url === '/app/current.json') {
          if (!current) return { ok: false, status: 404 };
          return { ok: true, status: 200, json: async () => ({ version: current, protocol: 1 }) };
        }
        page.heads++;
        return { ok: page.head < 400, status: page.head };
      },
    };
    const kept = {};
    for (const k of Object.keys(stubs)) {
      kept[k] = Object.getOwnPropertyDescriptor(globalThis, k);
      Object.defineProperty(globalThis, k, { value: stubs[k], configurable: true, writable: true });
    }
    page.document = stubs.document;
    try {
      await boot();
      page.text = text();
      if (during) await during(page);
    } finally {
      for (const k of Object.keys(stubs)) {
        if (kept[k]) Object.defineProperty(globalThis, k, kept[k]);
        else delete globalThis[k];
      }
    }
    return page;
  }
  const NEEDS = 'This server needs an update | There’s no web page for its version. Tell whoever invited you that the server needs an update. |  | ';
  const SOON = 'This page isn’t ready yet | The server runs a new version. Its web page should be here in a few minutes. |  | Reload';

  it('an older server, and a release candidate whose release is out: the server needs an update', async () => {
    for (const version of ['0.46.2', '0.47.8-rc.1']) {
      const p = await open({ version, head: 404, current: '0.47.8' });
      assert.equal(p.text, NEEDS);
      assert.equal(p.els.next.hidden(), true);
      assert.equal(p.timers.length, 0);
    }
  });

  it('a version as new as the newest here, or newer: soon, with Reload', async () => {
    for (const version of ['0.47.8', '0.47.9']) {
      const p = await open({ version, head: 404, current: '0.47.8', during: (q) => q.els.next.onclick() });
      assert.equal(p.text, SOON);
      assert.equal(p.els.next.hidden(), false);
      assert.equal(p.reloads, 1);
    }
  });

  it('the newest version unknown: reload, or tell whoever invited you', async () => {
    const p = await open({ head: 404, during: (q) => q.els.next.onclick() });
    assert.equal(p.text, 'This page isn’t available | There’s no web page for the server’s version. Reload in a few minutes. If that doesn’t help, tell whoever invited you that the server may need an update. |  | Reload');
    assert.equal(p.reloads, 1);
    assert.equal(p.timers.length, 0);
  });

  it('a version the address asked for: a button to the page without it, the rest of the address kept', async () => {
    const p = await open({ search: '?v=0.47.1&room=a', hash: '#x', head: 404, current: '0.47.8', during: (q) => q.els.next.onclick() });
    assert.equal(p.text, 'This address doesn’t work | It asks for a version that isn’t here. |  | Open the page');
    assert.deepEqual(p.went, ['/?room=a#x']);
  });

  it('soon: looks again about every minute while it is seen, and opens the page once it is there', async () => {
    const p = await open({
      head: 404, current: '0.47.8',
      during: async (q) => {
        const tick = async () => { const t = q.timers.pop(); assert.ok(t.ms >= 55000 && t.ms <= 65000, String(t.ms)); t.fn(); await new Promise((r) => setImmediate(r)); };
        await tick();
        assert.equal(q.heads, 2);
        q.document.visibilityState = 'hidden';
        await tick();
        assert.equal(q.heads, 2);
        q.document.visibilityState = 'visible';
        q.head = 200;
        await tick();
        assert.equal(q.timers.length, 0);
      },
    });
    assert.deepEqual(p.went, ['/app/0.47.8/index.html']);
  });

  it('soon: stops looking after 30 times', async () => {
    const p = await open({
      head: 404, current: '0.47.8',
      during: async (q) => {
        for (let i = 0; i < 40 && q.timers.length; i++) { q.timers.pop().fn(); await new Promise((r) => setImmediate(r)); }
      },
    });
    assert.equal(p.heads, 31);
    assert.equal(p.timers.length, 0);
  });

  it('nothing the page ever shows holds a word of ?v= or of the server’s version', async () => {
    for (const v of ['call 555 now', '0.47.1-callnow', '0.1.0-callnow', '<b>callnow</b>']) {
      const asked = await open({ search: `?v=${encodeURIComponent(v)}`, head: 404, current: '0.47.8' });
      const told = await open({ version: v, head: 404, current: '0.47.8' });
      for (const p of [asked, told]) {
        assert.ok(p.seen.length > 3);
        for (const line of p.seen) assert.doesNotMatch(line, /call|555|0\.47\.1|0\.1\.0/, line);
      }
    }
  });

  it('isBefore: the core, then a release candidate before its release, by number', () => {
    for (const [a, b] of [['0.47.7', '0.47.8-rc.1'], ['0.47.8-rc.1', '0.47.8'], ['0.47.8-rc.2', '0.47.8-rc.10']]) {
      assert.equal(isBefore(a, b), true, `${a} ${b}`);
      assert.equal(isBefore(b, a), false, `${b} ${a}`);
    }
    for (const v of ['0.47.8', '0.47.8-rc.1']) assert.equal(isBefore(v, v), false);
    assert.equal(isBefore('0.47.8', '0.47.8+a'), false);
    assert.equal(isBefore('x', '0.47.8'), null);
    assert.equal(missingPage('0.47.8', false, 'x').title, 'This page isn’t available');
  });

  it('a 503 for the web page is the server answering, not a missing version', async () => {
    const { els } = await open({ head: 503, current: '0.47.8' });
    assert.equal(els.title.textContent, 'Server error');
    assert.match(els.detail.textContent, /answered 503/);
  });

  it('a version that is here opens', async () => {
    const { went } = await open({ head: 200 });
    assert.deepEqual(went, ['/app/0.47.8/index.html']);
  });
});

describe('whose version it asks for', () => {
  const body = { version: '9.9.9', phase: 'ready' };
  async function asked(session, statusOf) {
    const prev = { fetch: globalThis.fetch, storage: Object.getOwnPropertyDescriptor(globalThis, 'sessionStorage') };
    const named = [];
    Object.defineProperty(globalThis, 'sessionStorage', { configurable: true, get: session });
    globalThis.fetch = async (url, init) => {
      assert.equal(url, '/boot-status', 'no session in the address');
      assert.equal(init.credentials, 'same-origin');
      assert.equal(init.cache, 'no-store');
      // As a browser does it: a value no header can carry throws.
      const who = new Headers(init.headers).get('authorization') || '';
      named.push(who);
      const status = statusOf(who);
      return { ok: status === 200, status, json: async () => body };
    };
    try {
      return { version: await resolveVersion({}), named };
    } finally {
      globalThis.fetch = prev.fetch;
      if (prev.storage) Object.defineProperty(globalThis, 'sessionStorage', prev.storage);
      else delete globalThis.sessionStorage;
    }
  }
  const holds = (token) => () => ({ getItem: (k) => (k === 'k2_web.session_token' ? token : null) });

  it("names this tab's session", async () => {
    assert.deepEqual(await asked(holds('tab-1'), () => 200), { version: '9.9.9', named: ['Bearer tab-1'] });
  });

  it('names nobody without one, or where the browser keeps none', async () => {
    assert.deepEqual((await asked(holds(null), () => 200)).named, ['']);
    assert.deepEqual((await asked(() => { throw new Error('blocked'); }, () => 200)).named, ['']);
  });

  it('a session the server refuses: asked once more without it', async () => {
    for (const status of [401, 403]) {
      assert.deepEqual(await asked(holds('tab-1'), (who) => (who ? status : 200)), { version: '9.9.9', named: ['Bearer tab-1', ''] });
    }
    const named = [];
    await assert.rejects(asked(holds('tab-1'), (who) => { named.push(who); return 403; }));
    assert.deepEqual(named, ['Bearer tab-1', ''], 'once, not for ever');
  });

  it('any other answer is the answer: not asked again', async () => {
    for (const status of [429, 500, 502, 504]) {
      const named = [];
      await assert.rejects(asked(holds('tab-1'), (who) => { named.push(who); return status; }), { status });
      assert.deepEqual(named, ['Bearer tab-1'], String(status));
    }
  });

  it('what no header can carry is no session', async () => {
    assert.deepEqual((await asked(holds(' tab-1\n'), () => 200)).named, ['Bearer tab-1'], 'trimmed');
    for (const odd of ['tab 1', 'tab\n1', 'tab\u00001', 't\u00e4b', '\u6f22', '   ']) {
      assert.deepEqual(await asked(holds(odd), () => 200), { version: '9.9.9', named: [''] }, JSON.stringify(odd));
    }
  });
});
