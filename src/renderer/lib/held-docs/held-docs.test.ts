// The held-docs list's rules (lib/held-docs/held-docs.ts): what the badge
// counts, how the list groups, Editing vs Viewing, and the since words.
import { describe, expect, it } from 'vitest'
import { agentColour, docAbsPath, groupByAgent, heldDocsLabel, hiddenCount, hiddenEditing, hiddenSummary, isEditing, tabsHoldFile, withLocalTabs, parseHeldDocs, sinceLabel, type HeldDocAgent, type HeldDocsSnapshot } from './held-docs'

const NOW = Date.UTC(2026, 11, 20, 14, 0, 0)

function agent(id: string, extra: Partial<HeldDocAgent> = {}): HeldDocAgent {
  return { id, name: id === 'a-quill' ? 'Quill' : 'Harbor', workspaceName: null, sidecar: null, role: 'editor', lastEditMs: null, openedAt: NOW - 5 * 60_000, claims: 0, editing: false, ...extra }
}

const SNAP: HeldDocsSnapshot = {
  revision: 4,
  docs: [
    { path: 'README.md', hasTab: false, agents: [agent('a-quill'), agent('a-harbor')] },
    { path: 'plan.md', hasTab: true, agents: [agent('a-quill')] },
    { path: 'notes/setup.md', hasTab: false, agents: [agent('a-harbor')] },
  ],
}

describe('parseHeldDocs', () => {
  it('reads the daemon\'s answer, and throws on a shape it does not know', () => {
    const snap = parseHeldDocs({
      revision: 7,
      docs: [{ path: 'README.md', hasTab: false, agents: [{ id: 'a-quill', name: 'Quill', workspaceName: 'quill', sidecar: null, role: 'viewer', lastEditMs: 9, openedAt: 12, claims: 2, editing: true }] }],
    })
    expect(snap).toEqual({ revision: 7, docs: [{ path: 'README.md', hasTab: false, agents: [{ id: 'a-quill', name: 'Quill', workspaceName: 'quill', sidecar: null, role: 'viewer', lastEditMs: 9, openedAt: 12, claims: 2, editing: true }] }] })
    expect(() => parseHeldDocs({ docs: [] })).toThrow()
    expect(() => parseHeldDocs({ revision: 1, docs: [{ path: 'a', agents: 'x' }] })).toThrow()
  })
})

describe('the badge', () => {
  it('guard: counts only docs with hasTab === false', () => {
    expect(hiddenCount(SNAP)).toBe(2)
    expect(hiddenCount({ revision: 1, docs: SNAP.docs.map((d) => ({ ...d, hasTab: true })) })).toBe(0)
    // An answer that leaves hasTab out is read as false by the parse only
    // when the daemon says false: anything but `true` is no tab.
    expect(hiddenCount(parseHeldDocs({ revision: 1, docs: [{ path: 'a.md', hasTab: true, agents: [] }, { path: 'b.md', hasTab: false, agents: [] }] }))).toBe(1)
    expect(hiddenCount(null)).toBe(0)
  })

  it('names the count for the button', () => {
    expect(heldDocsLabel(3)).toBe('Docs agents have open without a tab (3)')
    expect(heldDocsLabel(1)).toBe('Docs agents have open without a tab (1)')
    expect(heldDocsLabel(0)).toBe('No docs open by agents without a tab')
  })

  it('lights while an agent is editing a doc with no tab (a doc with a tab doesn\'t count)', () => {
    const snap: HeldDocsSnapshot = { revision: 1, docs: [{ path: 'a.md', hasTab: false, agents: [agent('a-quill')] }, { path: 'b.md', hasTab: true, agents: [agent('a-harbor', { editing: true })] }] }
    expect(hiddenEditing(snap)).toBe(false)
    snap.docs[0].agents[0].claims = 1
    expect(hiddenEditing(snap)).toBe(true)
    snap.docs[0].agents[0] = agent('a-quill', { editing: true })
    expect(hiddenEditing(snap)).toBe(true)
  })
})

describe('the list', () => {
  it('guard: groups docs by agent, so a doc two agents hold shows under each', () => {
    const groups = groupByAgent(SNAP)
    expect(groups.map((g) => g.name)).toEqual(['Harbor', 'Quill'])
    const paths = Object.fromEntries(groups.map((g) => [g.name, g.rows.map((r) => r.doc.path)]))
    expect(paths.Quill).toContain('README.md')
    expect(paths.Harbor).toContain('README.md')
    // In a group, docs with no tab come first.
    expect(paths.Quill).toEqual(['README.md', 'plan.md'])
    // Each row carries that agent's own state in the doc.
    expect(groups.every((g) => g.rows.every((r) => r.agent.id === g.agentId))).toBe(true)
  })

  it('guard: Editing is the daemon\'s editing (its 60 s, on its clock) or a live claim; else Viewing', () => {
    expect(isEditing({ editing: true, claims: 0 })).toBe(true)
    expect(isEditing({ editing: false, claims: 0 })).toBe(false)
    expect(isEditing({ editing: false, claims: 1 })).toBe(true)
    // The client clock never decides: a recent lastEditMs with editing false is Viewing.
    expect(isEditing(parseHeldDocs({ revision: 1, docs: [{ path: 'a.md', hasTab: false, agents: [{ id: 'a-quill', lastEditMs: Date.now(), openedAt: 1, claims: 0, editing: false }] }] }).docs[0].agents[0])).toBe(false)
    expect(isEditing(parseHeldDocs({ revision: 1, docs: [{ path: 'a.md', hasTab: false, agents: [{ id: 'a-quill', lastEditMs: 1, openedAt: 1, claims: 0, editing: true }] }] }).docs[0].agents[0])).toBe(true)
  })

  it('guard: one rule from openedAt: "for 12 min" under an hour, then "since" a clock time', () => {
    const clock = (at: number): string => `clock ${new Date(at).toISOString().slice(11, 16)}`
    expect(sinceLabel(NOW - 12 * 60_000, NOW, clock)).toBe('for 12 min')
    expect(sinceLabel(NOW - 59 * 60_000, NOW, clock)).toBe('for 59 min')
    expect(sinceLabel(NOW - 20_000, NOW, clock)).toBe('just now')
    expect(sinceLabel(NOW - 90 * 60_000, NOW, clock)).toMatch(/^since .*clock \d\d:\d\d$/)
    expect(sinceLabel(NOW - 90 * 60_000, NOW, clock)).not.toMatch(/min/)
  })

  it('guard: a doc the workspace layout holds a tab for counts as having one (never the other way)', () => {
    const root = '/w'
    const state = { tabs: [{ paneGroups: new Map([['pg', { items: [{ type: 'file-viewer', data: { filePath: '/w/README.md' } }] }]]) }], extraGroups: [] }
    const holds = (abs: string): boolean => tabsHoldFile(state, abs)
    expect(tabsHoldFile(state, '/w/README.md')).toBe(true)
    expect(tabsHoldFile(state, '/w/plan.md')).toBe(false)
    const eff = withLocalTabs(SNAP, root, holds)!
    expect(eff.docs.find((d) => d.path === 'README.md')?.hasTab).toBe(true)
    expect(hiddenCount(eff)).toBe(1)
    // plan.md: the daemon says it has a tab; no local tab doesn't undo that.
    expect(eff.docs.find((d) => d.path === 'plan.md')?.hasTab).toBe(true)
    // Nothing to change: the same snapshot back.
    expect(withLocalTabs(SNAP, root, () => false)).toBe(SNAP)
    // The button's summary: count x 2 + editing.
    const editingSnap: HeldDocsSnapshot = { revision: 1, docs: [{ path: 'README.md', hasTab: false, agents: [agent('a-quill', { editing: true })] }, { path: 'b.md', hasTab: false, agents: [agent('a-harbor')] }] }
    expect(hiddenSummary(editingSnap, root, () => false)).toBe(2 * 2 + 1)
    expect(hiddenSummary(editingSnap, root, holds)).toBe(1 * 2 + 0)
    expect(hiddenSummary(null, root, holds)).toBe(0)
  })

  it('an agent takes its own workspace\'s colour when the room lists it', () => {
    const projects = [{ id: 'p-quill', color: '#7c3aed' }]
    expect(agentColour('agent:p-quill', projects)).toBe('#7c3aed')
    expect(agentColour('agent:p-gone', projects)).toBeNull()
  })

  it('guard: a Windows workspace joins with backslashes and finds its own tabs', () => {
    const root = 'C:\\Users\\alex\\ws'
    expect(docAbsPath(root, 'notes/setup.md')).toBe('C:\\Users\\alex\\ws\\notes\\setup.md')
    expect(docAbsPath(`${root}\\`, 'README.md')).toBe('C:\\Users\\alex\\ws\\README.md')
    const state = { tabs: [{ paneGroups: new Map([['pg', { items: [{ type: 'file-viewer', data: { filePath: 'C:\\Users\\alex\\ws\\notes\\setup.md' } }] }]]) }], extraGroups: [] }
    expect(tabsHoldFile(state, docAbsPath(root, 'notes/setup.md'))).toBe(true)
    // Case-blind on Windows, and a forward-slash spelling is the same file.
    expect(tabsHoldFile(state, 'c:/users/alex/ws/notes/setup.md')).toBe(true)
    expect(tabsHoldFile(state, docAbsPath(root, 'notes/other.md'))).toBe(false)
  })

  it('says nothing about since without a join time (never 1970)', () => {
    expect(sinceLabel(0, NOW)).toBe('')
  })

  it('opens a workspace-relative path under the workspace folder', () => {
    expect(docAbsPath('/home/alex/projects/website', 'notes/setup.md')).toBe('/home/alex/projects/website/notes/setup.md')
    expect(docAbsPath('/home/alex/projects/website/', 'README.md')).toBe('/home/alex/projects/website/README.md')
  })
})
