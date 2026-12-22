// @vitest-environment jsdom
import { afterEach, describe, expect, it } from 'vitest'
import { cleanup, render } from '@testing-library/react'
import AgentIcon, { agentIconSvg, scopeSvgIds } from './AgentIcon'
import { ProviderIcon } from './ProviderIcon'
import antigravitySvg from '@/assets/llm-icons/antigravity.svg?raw'
import geminiSvg from '@/assets/llm-icons/gemini.svg?raw'

afterEach(cleanup)

/** The `<title>` of the vendored mark AgentIcon rendered. Throws on the
 *  `>_` fallback (an inline <svg> with no <title>). */
function markTitle(container: HTMLElement): string {
  const title = container.querySelector('span > svg > title')
  if (!title) throw new Error(`no vendored mark rendered: ${container.innerHTML.slice(0, 120)}`)
  return title.textContent ?? ''
}

function isTerminalFallback(container: HTMLElement): boolean {
  return container.querySelector('path[d="M7 8L12 12L7 16"]') !== null
}

describe('AgentIcon: Antigravity (agy)', () => {
  const agyForms = [
    'agy',
    'Antigravity',
    'agy --dangerously-skip-permissions',
    'agy --conversation 0f9e',
    '/home/u/.local/bin/agy',
    '/home/u/.local/bin/agy --dangerously-skip-permissions',
    '/Users/me/.antigravity/bin/agy',
    'C:\\Users\\me\\AppData\\Local\\agy.exe',
    'C:\\Users\\me\\AppData\\Roaming\\npm\\agy.cmd',
    'C:\\Users\\me\\AppData\\Local\\AGY.BAT --conversation 0f9e',
    '"C:\\Program Files\\agy\\agy.cmd" --conversation 0f9e',
    '"agy"',
  ]

  for (const form of agyForms) {
    it(`resolves ${JSON.stringify(form)} to the Antigravity mark, not >_`, () => {
      expect(agentIconSvg(form)).toBe(antigravitySvg)
      const { container } = render(<AgentIcon agent={form} size={14} />)
      expect(markTitle(container)).toBe('Antigravity')
      expect(isTerminalFallback(container)).toBe(false)
    })
  }

  it('maps the agy provider id through ProviderIcon', () => {
    const { container } = render(<ProviderIcon provider="agy" />)
    expect(markTitle(container)).toBe('Antigravity')
  })

  it('shows a provider id that names an object built-in as it is spelled', () => {
    for (const provider of ['constructor', 'toString', 'hasOwnProperty']) {
      const { container } = render(<ProviderIcon provider={provider} />)
      expect(container.querySelector('[data-agent-icon="model"]')).not.toBeNull()
      cleanup()
    }
  })

  it('does not take words that only contain agy', () => {
    for (const other of ['stagy', 'agyx', '/usr/bin/agyle', 'magyar']) {
      expect(agentIconSvg(other)).toBeNull()
    }
  })

  it('keeps Gemini as Gemini', () => {
    expect(agentIconSvg('gemini --yolo')).toBe(geminiSvg)
    expect(agentIconSvg('Antigravity (Gemini)')).toBe(antigravitySvg)
  })

  it('falls back to >_ only for an unknown CLI', () => {
    const { container } = render(<AgentIcon agent="/opt/bin/some-new-cli" size={14} />)
    expect(isTerminalFallback(container)).toBe(true)
    expect(container.querySelector('title')).toBeNull()
  })

  it('sizes the mark to every size the app uses', () => {
    for (const size of [12, 14, 16]) {
      const { container } = render(<AgentIcon agent="agy" size={size} />)
      const span = container.querySelector('span')
      if (!span) throw new Error('no wrapper span')
      expect(span.style.width).toBe(`${size}px`)
      expect(span.style.height).toBe(`${size}px`)
      expect(span.style.fontSize).toBe(`${size}px`)
      cleanup()
    }
  })
})

describe('AgentIcon: per-instance SVG ids', () => {
  it('gives two Antigravity icons on one page distinct mask and filter ids', () => {
    const { container } = render(
      <div>
        <AgentIcon agent="agy" />
        <AgentIcon agent="Antigravity" />
      </div>,
    )
    const ids = Array.from(container.querySelectorAll('[id]'), (el) => el.id)
    // 1 mask + 11 filters per copy.
    expect(ids.length).toBe(24)
    expect(new Set(ids).size).toBe(24)
    // Every url(#…) reference resolves inside its own copy.
    for (const svg of Array.from(container.querySelectorAll('svg'))) {
      const own = new Set(Array.from(svg.querySelectorAll('[id]'), (el) => el.id))
      const refs = Array.from(svg.innerHTML.matchAll(/url\(#([^)]+)\)/g), (m) => m[1])
      expect(refs.length).toBeGreaterThan(0)
      for (const ref of refs) expect(own.has(ref)).toBe(true)
    }
  })

  it('rewrites ids and their references, and leaves id-free markup alone', () => {
    const svg = '<svg><mask id="m"></mask><g mask="url(#m)" fill="url(#other)"></g><use href="#m"></use></svg>'
    expect(scopeSvgIds(svg, 'x1')).toBe(
      '<svg><mask id="m-x1"></mask><g mask="url(#m-x1)" fill="url(#other)"></g><use href="#m-x1"></use></svg>',
    )
    const plain = '<svg><path d="M0 0"></path></svg>'
    expect(scopeSvgIds(plain, 'x1')).toBe(plain)
  })
})

describe('AgentIcon: an unknown harness id', () => {
  function isModelBadge(container: HTMLElement): boolean {
    return container.querySelector('svg[data-agent-icon="model"]') !== null
  }

  it('ProviderIcon draws the generic model badge for a harness id with no mark', () => {
    for (const id of ['qwen-code', 'crush', 'my-local', 'kimi']) {
      const { container } = render(<ProviderIcon provider={id} />)
      expect(isModelBadge(container)).toBe(true)
      expect(isTerminalFallback(container)).toBe(false)
      cleanup()
    }
  })

  it('never draws an image that could break', () => {
    const { container } = render(<ProviderIcon provider="qwen-code" size={12} />)
    expect(container.querySelector('img')).toBeNull()
    const svg = container.querySelector('svg')
    if (!svg) throw new Error('no badge svg')
    expect(svg.getAttribute('width')).toBe('12')
    expect(svg.getAttribute('height')).toBe('12')
  })

  it('draws the badge for an empty provider id too', () => {
    const { container } = render(<ProviderIcon provider="" />)
    expect(isModelBadge(container)).toBe(true)
  })

  it('keeps the brand mark for a profile whose id has one', () => {
    const { container } = render(<ProviderIcon provider="opencode" />)
    expect(isModelBadge(container)).toBe(false)
    expect(container.querySelector('span > svg')).not.toBeNull()
    cleanup()
    const agy = render(<ProviderIcon provider="agy" />)
    expect(markTitle(agy.container)).toBe('Antigravity')
  })

  it('AgentIcon keeps >_ for an unknown command unless asked for the badge', () => {
    const term = render(<AgentIcon agent="qwen-code" />)
    expect(isTerminalFallback(term.container)).toBe(true)
    expect(isModelBadge(term.container)).toBe(false)
    cleanup()
    const badge = render(<AgentIcon agent="qwen-code" unknown="model" />)
    expect(isModelBadge(badge.container)).toBe(true)
    expect(isTerminalFallback(badge.container)).toBe(false)
  })

  it('aider keeps its own mark with either fallback', () => {
    const { container } = render(<AgentIcon agent="aider" unknown="model" />)
    expect(isModelBadge(container)).toBe(false)
    expect(container.querySelector('text')?.textContent).toBe('A')
  })
})
