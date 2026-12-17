// @vitest-environment jsdom
// The secret card is built on the shared card parts (cardControls), so it
// sits beside a permission card and a choice card as one family: no colour
// of its own, Save the primary button, every field a CardField, Not now the
// shared Dismiss's look (still one tap) with the time frame beside it, and a closed card's state
// as a tag. Every state still says its words.
import { afterEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react'
import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { SecretCard } from './SecretCard'
import { SECRET_KIND_ASK, savedButUnmarked, secretAsk } from './secretCardAsk'
import { DaemonHttpError } from '@/lib/daemon-http-error'
import { CARD_CONTROL_RADIUS, CARD_FIELD_DISABLED } from './cardControls'
import type { OverlaySecret } from './overlayThread'

afterEach(() => cleanup())

const SITE = ['https://api.example.com:443']

function refusal(code: string, hint: string): Error {
  return new Error(JSON.stringify({ ok: false, error: { code, hint } }))
}

function draw(secret: Partial<OverlaySecret>, extra: { onSubmit?: () => Promise<void>; onDismiss?: () => unknown; answeredBy?: string } = {}) {
  const onDismiss = vi.fn(extra.onDismiss ?? (() => undefined))
  const r = render(
    <SecretCard
      secret={{ name: 'SUDO_PASSWORD', status: 'pending', ...secret }}
      agent="ops"
      workspace="ops"
      server="build-box"
      answeredBy={extra.answeredBy}
      onSubmit={extra.onSubmit ?? (async () => undefined)}
      onDismiss={onDismiss}
    />,
  )
  return { ...r, onDismiss }
}

const byId = (id: string): HTMLElement => screen.getByTestId(id)
const words = (id: string): string => byId(id).textContent ?? ''
const paste = (v: string): void => {
  fireEvent.change(byId('thread-secret-field'), { target: { value: v } })
}

describe('guard: the secret card is on the shared card parts', () => {
  it('guard: no hex colour in the secret card’s files', () => {
    for (const f of ['SecretCard.tsx', 'SecretCardClosed.tsx']) {
      const src = readFileSync(resolve(__dirname, f), 'utf8')
      expect([f, src.match(/#[0-9a-fA-F]{3,8}\b/g) ?? []]).toEqual([f, []])
    }
  })

  it('guard: Save is a CardButton with the accent fill; Save anyway is the danger fill', async () => {
    draw({ hosts: SITE }, { onSubmit: () => Promise.reject(refusal('card_host_mismatch', 'this looks like a Stripe key')) })
    const save = byId('thread-secret-submit')
    expect(save.getAttribute('data-card-primary')).toBe('')
    expect(save.getAttribute('style') ?? '').toContain('--thread-card-accent-fill')
    expect(save.getAttribute('style') ?? '').toContain('--thread-card-on-accent')
    paste('k2test_VALUE')
    await act(async () => {
      fireEvent.click(save)
    })
    const anyway = byId('thread-secret-submit')
    expect(anyway.textContent).toBe('Save anyway')
    expect(anyway.getAttribute('data-card-primary')).toBeNull()
    expect(anyway.getAttribute('data-card-danger')).toBe('')
    expect(anyway.getAttribute('style') ?? '').toContain('--thread-card-danger-fill')
  })

  it('guard: every text field is a CardField (Basic login, Advanced and the site field too)', () => {
    draw({ hosts: SITE, delivery: 'fetch', inject: { dst: 'header:X-Api-Key', fmt: '{}' } })
    fireEvent.click(byId('thread-secret-advanced-toggle'))
    const inputs = Array.from(byId('thread-secret-card').querySelectorAll('input')).filter((i) => i.type !== 'radio')
    expect(inputs.map((i) => i.getAttribute('data-testid'))).toEqual([
      'thread-secret-field',
      'thread-secret-inject-header',
      'thread-secret-inject-format',
      'thread-secret-site-input',
    ])
    for (const i of inputs) expect([i.getAttribute('data-testid'), !!i.closest('[data-card-field]')]).toEqual([i.getAttribute('data-testid'), true])
    cleanup()
    draw({ hosts: SITE, delivery: 'fetch', inject: { dst: 'basic', fmt: '{}' } })
    for (const id of ['thread-secret-user', 'thread-secret-field']) expect([id, !!byId(id).closest('[data-card-field]')]).toEqual([id, true])
  })

  it('guard: the password stays masked until the eye; never autocompleted or spell-checked', () => {
    draw({ hosts: SITE })
    const field = byId('thread-secret-field') as HTMLInputElement
    expect(field.type).toBe('password')
    expect(field.getAttribute('autocomplete')).toBe('off')
    expect(field.getAttribute('spellcheck')).toBe('false')
    const eye = byId('thread-secret-reveal')
    expect(eye.getAttribute('aria-label')).toBeTruthy()
    expect(eye.getAttribute('aria-pressed')).toBe('false')
    fireEvent.click(eye)
    expect(field.type).toBe('text')
    expect(field.getAttribute('autocomplete')).toBe('off')
    expect(field.getAttribute('spellcheck')).toBe('false')
    fireEvent.click(eye)
    expect(field.type).toBe('password')
  })

  it('guard: Advanced opens with a drawn chevron, not text arrows', () => {
    draw({ hosts: SITE })
    const toggle = byId('thread-secret-advanced-toggle')
    expect(toggle.textContent).toBe('Advanced')
    expect(toggle.querySelector('svg')).toBeTruthy()
  })

  it('guard: the time frame sits in the footer beside Not now, not in the header', () => {
    draw({ hosts: SITE, expiresAt: Math.floor(Date.now() / 1000) + 3 * 86400 })
    expect(words('thread-secret-expiry')).toBe('expires in 3 days')
    expect(byId('thread-secret-header').contains(byId('thread-secret-expiry'))).toBe(false)
    const row = byId('thread-secret-dismiss').parentElement as HTMLElement
    expect(row.contains(byId('thread-secret-expiry'))).toBe(true)
    expect(words('thread-secret-dismiss')).toBe('Not now')
  })

  it('guard: Not now has the shared Dismiss’s look and declines in one tap, with no reason step', () => {
    const { onDismiss } = draw({ hosts: SITE })
    const notNow = byId('thread-secret-dismiss')
    expect(notNow.className).toContain('text-[var(--thread-card-muted')
    expect(notNow.className).toContain('text-[10px]')
    fireEvent.click(notNow)
    expect(onDismiss).toHaveBeenCalledTimes(1)
    expect(screen.queryByTestId('thread-card-dismiss-form')).toBeNull()
    expect(screen.queryByTestId('thread-card-dismiss-reason')).toBeNull()
    expect(words('thread-secret-picked')).toBe('SUDO_PASSWORD Not now…')
  })
})

describe('guard: every state of the secret card still says its words', () => {
  it('guard: pending (a sudo password for a remote machine)', () => {
    draw({ delivery: 'file', secretKind: 'password', prompt: 'The sudo password for build-box, to install packages.' })
    expect(words('thread-secret-header')).toBe('ops asks for a passwordSaved as SUDO_PASSWORD · ops · build-box')
    expect((byId('thread-secret-field') as HTMLInputElement).placeholder).toBe('Type or paste the password')
    expect(words('thread-secret-prompt')).toBe('ops says: The sudo password for build-box, to install packages.')
    expect(words('thread-secret-plan')).toBe('ops will get this as a file it can read, for this workspace.')
    expect(words('thread-secret-hint')).toBe('Not right? Tell ops in the chat; it can cancel this and ask again.')
    expect(words('thread-secret-submit')).toBe('Save')
    expect(words('thread-secret-dismiss')).toBe('Not now')
  })

  it('guard: the Basic login’s two fields', () => {
    draw({ hosts: SITE, delivery: 'fetch', inject: { dst: 'basic', fmt: '{}' } })
    expect((screen.getByLabelText('User') as HTMLInputElement).placeholder).toBe('User')
    expect((screen.getByLabelText('Password') as HTMLInputElement).placeholder).toBe('Password')
  })

  it('guard: warning, error, saving and saved', async () => {
    let fail: (e: unknown) => void = () => undefined
    let pass: () => void = () => undefined
    const calls: string[] = []
    draw(
      { hosts: SITE },
      {
        onSubmit: () =>
          new Promise<void>((res, rej) => {
            calls.push('save')
            pass = res
            fail = rej
          }),
      },
    )
    paste('k2test_VALUE')
    fireEvent.click(byId('thread-secret-submit'))
    expect(words('thread-secret-picked')).toBe('SUDO_PASSWORD Saving…')
    await act(async () => fail(refusal('card_host_mismatch', 'this looks like a Stripe key, but it goes elsewhere')))
    expect(words('thread-secret-warning')).toContain('Check this first.')
    expect(byId('thread-secret-card').getAttribute('data-warning')).toBe('card_host_mismatch')
    fireEvent.click(byId('thread-secret-submit'))
    await act(async () => fail(refusal('vault_locked', 'the vault is locked')))
    expect(words('thread-secret-error')).toBe('the vault is locked')
    fireEvent.click(byId('thread-secret-submit'))
    await act(async () => pass())
    expect(words('thread-secret-picked')).toBe('SUDO_PASSWORD Saved')
    expect(calls).toHaveLength(3)
  })

  it('guard: Save is disabled and dimmed while saving and after saved, never marked or ringed', async () => {
    let pass: () => void = () => undefined
    draw({ hosts: SITE }, { onSubmit: () => new Promise<void>((res) => { pass = res }) })
    const looksDisabled = (): void => {
      const save = byId('thread-secret-submit') as HTMLButtonElement
      expect(save.disabled).toBe(true)
      expect(save.className).toContain('disabled:opacity-50')
      expect(save.getAttribute('data-chosen')).toBeNull()
      expect(save.getAttribute('aria-pressed')).toBeNull()
      expect(save.className).not.toMatch(/(^|\s)outline(\s|$)/)
    }
    paste('k2test_VALUE')
    fireEvent.click(byId('thread-secret-submit'))
    expect(words('thread-secret-picked')).toBe('SUDO_PASSWORD Saving…')
    looksDisabled()
    await act(async () => pass())
    expect(words('thread-secret-picked')).toBe('SUDO_PASSWORD Saved')
    looksDisabled()
  })

  it('guard: saved, but the card couldn’t be marked: the sentence in full, as saved (not an error), and Save stays off', async () => {
    const HINT = "SUDO_PASSWORD is saved in the vault, but its card couldn't be marked as set: the server can't save Thread messages right now. Don't send it again."
    let sent = 0
    draw(
      { hosts: SITE },
      {
        onSubmit: async () => {
          sent += 1
          throw refusal('store', HINT)
        },
      },
    )
    paste('k2test_VALUE')
    await act(async () => {
      fireEvent.click(byId('thread-secret-submit'))
    })
    expect(words('thread-secret-saved-note')).toBe(HINT)
    expect(byId('thread-secret-saved-note').getAttribute('style') ?? '').toContain('--thread-card-warn-text')
    expect(screen.queryByTestId('thread-secret-error')).toBeNull()
    expect(words('thread-secret-picked')).toBe('SUDO_PASSWORD Saved')
    expect((byId('thread-secret-submit') as HTMLButtonElement).disabled).toBe(true)
    expect((byId('thread-secret-dismiss') as HTMLButtonElement).disabled).toBe(true)
    expect((byId('thread-secret-field') as HTMLInputElement).value).toBe('')
    await act(async () => {
      fireEvent.click(byId('thread-secret-submit'))
    })
    expect(sent).toBe(1)
  })

  it('guard: the "saved, but" answer is read from what the app really throws (the daemon client’s error)', () => {
    const HINT = "SUDO_PASSWORD is saved in the vault, but its card couldn't be marked as set: the server can't save Thread messages right now. Don't send it again."
    expect(savedButUnmarked(new DaemonHttpError(HINT, 500, 'store'))).toBe(HINT)
    expect(savedButUnmarked(new DaemonHttpError("the server can't save Thread messages right now", 500, 'store'))).toBeNull()
    expect(savedButUnmarked(new DaemonHttpError(HINT, 409, 'card_not_pending'))).toBeNull()
  })

  it('guard: the new code alone means saved, but, whatever the words (0.47.7 and later)', async () => {
    expect(savedButUnmarked(new DaemonHttpError('the store refused the step', 500, 'card_not_marked'))).toBe('the store refused the step')
    expect(savedButUnmarked(new DaemonHttpError('', 500, 'card_not_marked'))).toContain('Don’t send it again.')
    let sent = 0
    draw(
      { hosts: SITE },
      {
        onSubmit: async () => {
          sent += 1
          throw refusal('card_not_marked', 'Any words at all.')
        },
      },
    )
    paste('k2test_VALUE')
    await act(async () => {
      fireEvent.click(byId('thread-secret-submit'))
    })
    expect(words('thread-secret-saved-note')).toBe('Any words at all.')
    expect(screen.queryByTestId('thread-secret-error')).toBeNull()
    expect(words('thread-secret-picked')).toBe('SUDO_PASSWORD Saved')
    expect((byId('thread-secret-submit') as HTMLButtonElement).disabled).toBe(true)
    expect(sent).toBe(1)
  })

  it('guard: after saved, but, every field the card owns is disabled (dimmed by CardField) and typing sends nothing', async () => {
    let sent = 0
    draw(
      { hosts: SITE, delivery: 'fetch', inject: { dst: 'header:X-Api-Key', fmt: '{}' } },
      {
        onSubmit: async () => {
          sent += 1
          throw refusal('card_not_marked', 'Saved in the vault, but not marked.')
        },
      },
    )
    fireEvent.click(byId('thread-secret-advanced-toggle'))
    paste('k2test_VALUE')
    await act(async () => {
      fireEvent.click(byId('thread-secret-submit'))
    })
    expect(words('thread-secret-saved-note')).toBe('Saved in the vault, but not marked.')
    // Its own `disabled`, or a disabled fieldset around it (Advanced): the browser takes no typing either way.
    const off = (el: HTMLInputElement | HTMLButtonElement): boolean => el.disabled || el.closest('fieldset[disabled]') !== null
    const card = byId('thread-secret-card')
    const inputs = Array.from(card.querySelectorAll('input'))
    expect(inputs.length).toBeGreaterThan(5)
    for (const i of inputs) expect([i.getAttribute('data-testid') ?? i.getAttribute('aria-label') ?? i.value, off(i)]).toEqual([i.getAttribute('data-testid') ?? i.getAttribute('aria-label') ?? i.value, true])
    for (const id of ['thread-secret-reveal', 'thread-secret-site-add']) expect([id, off(byId(id) as HTMLButtonElement)]).toEqual([id, true])
    for (const box of Array.from(card.querySelectorAll<HTMLElement>('[data-card-field]'))) expect(box.className).toContain(CARD_FIELD_DISABLED)
    expect(byId('thread-secret-field').className).toContain('disabled:cursor-not-allowed')
    // A change that slips through anyway still sends nothing.
    fireEvent.change(byId('thread-secret-field'), { target: { value: 'again' } })
    await act(async () => {
      fireEvent.click(byId('thread-secret-submit'))
    })
    expect((byId('thread-secret-submit') as HTMLButtonElement).disabled).toBe(true)
    expect(sent).toBe(1)
  })

  it('guard: the old fallback (0.47.6 servers): store with the sentence is still saved, but', () => {
    const HINT = "SUDO_PASSWORD is saved in the vault, but its card couldn't be marked as set: the server can't save Thread messages right now. Don't send it again."
    expect(savedButUnmarked(new DaemonHttpError(HINT, 500, 'store'))).toBe(HINT)
    expect(savedButUnmarked(refusal('store', HINT))).toBe(HINT)
  })

  it('guard: any other store refusal is still an error, and Save comes back', async () => {
    draw({ hosts: SITE }, { onSubmit: () => Promise.reject(refusal('store', "the server can't save Thread messages right now")) })
    paste('k2test_VALUE')
    await act(async () => {
      fireEvent.click(byId('thread-secret-submit'))
    })
    expect(words('thread-secret-error')).toBe("the server can't save Thread messages right now")
    expect(screen.queryByTestId('thread-secret-saved-note')).toBeNull()
    expect((byId('thread-secret-submit') as HTMLButtonElement).disabled).toBe(false)
  })

  it('guard: update needed, and the no-site note', () => {
    draw({ hosts: SITE, delivery: 'fetch', inject: { dst: 'cookie:sid', fmt: '{}' } })
    expect(words('thread-secret-update')).toContain('to answer this card.')
    cleanup()
    draw({ delivery: 'fetch', hosts: [] })
    expect(words('thread-secret-no-site')).toContain('didn\'t name a site, so this is saved as a file for ops.')
  })

  it('guard: Advanced open says each of its parts', () => {
    draw({ hosts: SITE, secretKind: 'api_key' })
    fireEvent.click(byId('thread-secret-advanced-toggle'))
    expect(words('thread-secret-delivery')).toContain('How ops uses it')
    expect(words('thread-secret-inject')).toContain('sends it')
    expect(words('thread-secret-sites')).toContain('Only send it to')
    expect(words('thread-secret-site')).toContain('api.example.com')
    expect(words('thread-secret-scope')).toContain('Keep it for')
    expect(words('thread-secret-honest')).toContain('Use a restricted key if you can.')
  })

  it('guard: the closed states, each with its tag', () => {
    const cases: Array<[Partial<OverlaySecret>, string, string, string | null]> = [
      [{ status: 'set', ref: 'k2v://ws/ops/SUDO_PASSWORD' }, 'Saved', 'SUDO_PASSWORD saved by You as k2v://ws/ops/SUDO_PASSWORD', null],
      [{ status: 'voided' }, 'Not given', 'SUDO_PASSWORD not given', null],
      [{ status: 'voided', closedAs: 'dismissed', closeReason: 'Wrong machine' }, 'Dismissed', 'SUDO_PASSWORD not given', 'Dismissed by You: Wrong machine'],
      [{ status: 'voided', closedAs: 'withdrawn' }, 'Withdrawn', 'SUDO_PASSWORD not given', 'Withdrawn by ops'],
      [{ status: 'expired' }, 'Expired', 'SUDO_PASSWORD request expired', null],
    ]
    for (const [secret, tag, line, closed] of cases) {
      draw(secret, { answeredBy: 'You' })
      expect([tag, words('thread-secret-state')]).toEqual([tag, tag])
      expect([tag, words('thread-secret-set')]).toEqual([tag, line])
      expect([tag, screen.queryByTestId('thread-secret-closed')?.textContent ?? null]).toEqual([tag, closed])
      expect([tag, screen.queryByTestId('thread-secret-field')]).toEqual([tag, null])
      cleanup()
    }
  })
})

describe('guard: the headline says what is asked for, by kind', () => {
  // The one table: kind → headline words and placeholder.
  const TABLE: Array<[string | undefined, OverlaySecret['inject'] | undefined, string, string]> = [
    ['password', undefined, 'ops asks for a password', 'Type or paste the password'],
    ['server_login', undefined, 'ops asks for a password', 'Type or paste the password'],
    ['app_pass', undefined, 'ops asks for a password', 'Type or paste the password'],
    ['api_key', undefined, 'ops asks for an API key', 'Paste the API key'],
    ['generic', undefined, 'ops asks for a secret', 'Paste the value'],
    ['tls_key', undefined, 'ops asks for a secret', 'Paste the value'],
    [undefined, undefined, 'ops asks for a secret', 'Paste the value'],
    ['api_key', { dst: 'basic', fmt: 'robot:{}' }, 'ops asks for a sign-in', 'Paste the password for robot'],
    [undefined, { dst: 'basic', fmt: '{}' }, 'ops asks for a sign-in', 'Password'],
  ]
  for (const [kind, inject, headline, placeholder] of TABLE) {
    it(`guard: ${kind ?? 'no kind'}${inject ? ' (Basic login)' : ''}: “${headline}”`, () => {
      draw({ name: 'DEMO_KEY', secretKind: kind, hosts: SITE, delivery: 'fetch', ...(inject ? { inject } : {}) })
      const header = byId('thread-secret-header')
      expect(header.firstElementChild?.textContent).toBe(headline)
      // The name is a small detail line, never the headline.
      expect(header.firstElementChild?.textContent).not.toContain('DEMO_KEY')
      expect(words('thread-secret-name')).toBe('DEMO_KEY')
      expect(byId('thread-secret-name').parentElement?.textContent?.startsWith('Saved as DEMO_KEY')).toBe(true)
      expect((byId('thread-secret-field') as HTMLInputElement).placeholder).toBe(placeholder)
    })
  }

  it('guard: the table maps only kinds the vault has, and an unknown one asks for a secret', () => {
    expect(Object.keys(SECRET_KIND_ASK).sort()).toEqual(['api_key', 'app_pass', 'password', 'server_login'])
    expect(secretAsk('toString', false).noun).toBe('a secret')
    expect(secretAsk('password', true).noun).toBe('a sign-in')
  })
})

describe('guard: every control on the secret card takes the shared corner', () => {
  it('guard: no hand-set radius in the secret card’s files', () => {
    for (const f of ['SecretCard.tsx', 'SecretCardClosed.tsx']) {
      const src = readFileSync(resolve(__dirname, f), 'utf8')
      expect([f, src.match(/rounded-none|rounded-(?:sm|md|lg|xl|2xl|3xl|full)\b|rounded-\[\d|borderRadius|border-radius/g) ?? []]).toEqual([f, []])
    }
  })

  it('guard: each button, field and chip carries the shared control radius (cut by the chamfer in Terminal)', async () => {
    draw({ hosts: SITE, delivery: 'fetch', inject: { dst: 'header:X-Api-Key', fmt: '{}' } }, { onSubmit: () => Promise.reject(refusal('card_host_mismatch', 'this looks like a Stripe key')) })
    fireEvent.click(byId('thread-secret-advanced-toggle'))
    paste('k2test_VALUE')
    await act(async () => {
      fireEvent.click(byId('thread-secret-submit'))
    })
    expect(words('thread-secret-submit')).toBe('Save anyway')
    const card = byId('thread-secret-card')
    const controls = [
      ...Array.from(card.querySelectorAll<HTMLElement>('button')),
      ...Array.from(card.querySelectorAll<HTMLElement>('[data-card-field]')),
      ...Array.from(card.querySelectorAll<HTMLElement>('[data-testid="thread-secret-site"]')),
    ]
    const named = (el: HTMLElement): string => el.getAttribute('data-testid') ?? el.getAttribute('aria-label') ?? el.textContent ?? ''
    for (const id of ['thread-secret-submit', 'thread-secret-site-add', 'thread-secret-reveal', 'thread-secret-dismiss', 'thread-secret-advanced-toggle']) {
      expect(controls.map(named)).toContain(id)
    }
    expect(controls.length).toBeGreaterThan(8)
    for (const el of controls) {
      expect([named(el), el.className.includes(CARD_CONTROL_RADIUS)]).toEqual([named(el), true])
      expect([named(el), el.className]).not.toEqual([named(el), expect.stringContaining('rounded-none')])
    }
    // Boxes that draw an edge (Save anyway, Add, the fields, the chips) are cut in Terminal.
    for (const el of controls.filter((c) => c.hasAttribute('data-card-field') || c.getAttribute('data-testid') === 'thread-secret-site' || c.hasAttribute('data-label'))) {
      expect([named(el), el.hasAttribute('data-chamfer')]).toEqual([named(el), true])
    }
  })
})
