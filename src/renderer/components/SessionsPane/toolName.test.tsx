// @vitest-environment jsdom
import { afterEach, describe, it, expect } from 'vitest'
import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import { cleanup, render } from '@testing-library/react'
import { ToolName } from './SessionRow'
import type { SessionItem } from '@/lib/sessions-model'

const item = (over: Partial<SessionItem>): SessionItem => ({ kind: 'sidecar', tool: 'claude', name: 'grader-words', ...over }) as SessionItem

describe('ToolName and the tray width', () => {
  afterEach(cleanup)

  it('guard: screen readers hear the tool once, after the name, set apart', () => {
    const { container } = render(<ToolName item={item({})} />)
    expect(container.textContent).toBe(', Claude')
  })

  it('guard: a session called by its tool\'s name is not read the tool twice', () => {
    const { container } = render(<ToolName item={item({ name: 'Claude' })} />)
    expect(container.textContent).toBe('')
  })

  it('guard: the tray never runs past the window: 240 wide at most, 12px clear of each edge', () => {
    const css = readFileSync(join(__dirname, 'sessions-pane.css'), 'utf8').replace(/\/\*[\s\S]*?\*\//g, '')
    expect(css).toMatch(/\[data-sessions-tray\]\s*\{[^}]*max-width:\s*calc\(var\(--k2-vw\) - 24px\)/)
  })
})
