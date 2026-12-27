// @vitest-environment jsdom
// Resetting a person's password, on both pages (server logins and App users): what the done page shows.
// Typed by hand and kept (the server's answer says it isn't temporary): the person who typed it knows it, so it is
// shown nowhere and held nowhere. Typed and temporary, or made by K5: shown once, with its copy line, as before.
import React from 'react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, within } from '@testing-library/react'
import { noteAsked } from '@/lib/dialog-keys'

const net = vi.hoisted(() => ({ temporary: false, generated: 'made-pw-Q7v2x9Lk', sent: [] as Array<Record<string, unknown>> }))

vi.mock('./admin-access-api', async (orig) => ({
  ...(await orig<typeof import('./admin-access-api')>()),
  userPostChecked: vi.fn(async (_suffix: string, body: Record<string, unknown>) => {
    net.sent.push(body)
    return new Response(JSON.stringify({ ok: true, mustChangePassword: net.temporary }), { status: 200 })
  }),
}))

import { ResetPasswordDialog } from './AdminAccessDialogs'
import { AppUserResetDialog } from './AppUserDialogs'
import { DEFAULT_POLICY } from './admin-access-api'
import type { PersonRow } from './user-access-api'

const TYPED = 'typed-pw-Hn4c8Rw2'
const PERSON: PersonRow = { id: 'u1', username: 'ada', fullName: null, roleId: null, roleName: null, defaultRooms: [], defaultRoomHandles: [], email: null, tiedReasons: [] }

beforeEach(() => {
  noteAsked()
  net.temporary = false
  net.sent = []
})
afterEach(cleanup)

type Page = 'server login' | 'App user' | 'own login'
function open(page: Page): void {
  if (page === 'App user') {
    const post = vi.fn(async (_route: string, body: Record<string, unknown>) => ({
      username: 'ada',
      passwordMustChange: net.temporary,
      ...(body.generate ? { generatedPassword: net.generated } : {}),
    }))
    render(<AppUserResetDialog person={PERSON} post={post} onClose={() => {}} onDone={() => {}} onLink={() => {}} />)
  } else {
    render(
      <ResetPasswordDialog
        user={{ username: page === 'own login' ? 'zoe' : 'ada', disabled: false }}
        policy={DEFAULT_POLICY}
        ownLogin={page === 'own login'}
        onClose={() => {}}
        onDone={() => {}}
      />,
    )
  }
}

async function reset(how: 'typed' | 'made'): Promise<HTMLElement> {
  if (how === 'typed') {
    fireEvent.click(screen.getByLabelText('Type one'))
    fireEvent.change(screen.getByLabelText('Password'), { target: { value: TYPED } })
  }
  fireEvent.click(screen.getByRole('button', { name: 'Reset password' }))
  return screen.findByTestId('reset-done-dialog')
}

/** Typed and kept: the sheet says only that it worked (title, one sentence, Done), and the typed
 *  password stands nowhere: not in the page, not in any field's value, no copy line. */
function onlyDone(done: HTMLElement, sentence: string): void {
  expect(document.documentElement.outerHTML).not.toContain(TYPED)
  for (const input of document.querySelectorAll('input, textarea')) expect((input as HTMLInputElement).value).not.toContain(TYPED)
  expect(within(done).queryByTestId('one-time-secret')).toBeNull()
  expect(done.textContent).toBe(`Password reset${sentence}Done`)
}

/** Where the focus is on a done sheet, in words. */
async function focusOn(done: HTMLElement): Promise<string> {
  await new Promise((r) => setTimeout(r, 50))
  const a = document.activeElement
  if (a === within(done).queryByRole('button', { name: 'Done' })) return 'Done'
  return a && done.contains(a) ? 'the sheet' : 'outside'
}

describe('Reset password, done: a typed password that is kept isn\'t shown again', () => {
  for (const page of ['server login', 'App user'] as const) {
    it(`guard: ${page}, typed and kept: only "ada’s password was successfully reset.", the password nowhere`, async () => {
      open(page)
      if (page === 'server login') fireEvent.click(screen.getByLabelText('Let them keep this password'))
      net.temporary = false
      onlyDone(await reset('typed'), 'ada’s password was successfully reset.')
    })

    it(`${page}, typed and temporary: shown once with its copy line, as before`, async () => {
      open(page)
      net.temporary = true
      const done = await reset('typed')
      expect(within(done).getByTestId('one-time-secret').textContent).toContain(TYPED)
      expect(done.textContent).toContain('won’t show this password again')
    })

    for (const temporary of [true, false])
      it(`${page}, made by K5 (${temporary ? 'temporary' : 'kept'}): shown once with its copy line, as before`, async () => {
        open(page)
        if (page === 'server login' && !temporary) fireEvent.click(screen.getByLabelText('Let them keep this password'))
        net.temporary = temporary
        const done = await reset('made')
        const line = within(done).getByTestId('one-time-secret')
        expect(line.textContent!.length).toBeGreaterThan('Password'.length)
        if (page === 'App user') expect(line.textContent).toContain(net.generated)
        expect(done.textContent).toContain('won’t show this password again')
      })
  }

  it('guard: the server says kept although the box was not ticked: its answer counts, the password isn\'t shown', async () => {
    open('server login')
    net.temporary = false
    onlyDone(await reset('typed'), 'ada’s password was successfully reset.')
  })

  it('guard: the server says temporary although the box was ticked: its answer counts, shown once as before', async () => {
    open('server login')
    fireEvent.click(screen.getByLabelText('Let them keep this password'))
    net.temporary = true
    const done = await reset('typed')
    expect(within(done).getByTestId('one-time-secret').textContent).toContain(TYPED)
  })

  it('guard: your own login, typed: only "Your password was successfully reset.", the password nowhere', async () => {
    open('own login')
    net.temporary = false
    onlyDone(await reset('typed'), 'Your password was successfully reset.')
  })

  it('guard: the focus on the new page is where it is on today\'s done page', async () => {
    open('App user')
    net.temporary = true
    const before = await focusOn(await reset('typed'))
    cleanup()
    open('App user')
    net.temporary = false
    expect(await focusOn(await reset('typed'))).toBe(before)
  })

  it('guard: a reset that answered no password for another reason (made, none returned) keeps its page', async () => {
    net.generated = ''
    open('App user')
    net.temporary = true
    const done = await reset('made')
    expect(within(done).getByText('New password for ada')).toBeTruthy()
    expect(within(done).getByTestId('reset-next-steps').textContent).toContain('Take the password you typed')
    net.generated = 'made-pw-Q7v2x9Lk'
  })
})
