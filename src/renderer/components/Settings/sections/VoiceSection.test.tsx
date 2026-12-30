// @vitest-environment jsdom
//
// Settings → Voice → Noise removal (Sew 0.10.2): on unless this computer's
// person turned it off; the switch saves the choice through the voice prefs
// (which also send it to the native engine), and the line under it says
// what each position means.

import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { afterEach, describe, expect, it, vi } from 'vitest'

type Prefs = { noiseRemoval: boolean; instantSelfView?: boolean }
const h = vi.hoisted(() => ({ prefs: { noiseRemoval: true } as { noiseRemoval: boolean; instantSelfView?: boolean }, setPrefs: vi.fn(), web: false, mac: true }))

vi.mock('@/lib/is-web', () => ({ isWebClient: () => h.web }))
vi.mock('@/lib/desktop-chrome', async (importOriginal) => ({ ...(await importOriginal<typeof import('@/lib/desktop-chrome')>()), isMacPlatform: () => h.mac }))
vi.mock('@/stores/voice', () => ({
  useVoice: (sel: (s: { prefs: Prefs }) => unknown) => sel({ prefs: h.prefs }),
  voice: { setPrefs: (p: unknown) => h.setPrefs(p) },
}))

import { instantSelfViewShown, VoiceSection, VOICE_INSTANT_MANIFEST, VOICE_MANIFEST } from './VoiceSection'
import { PRODUCT_NAME_PATTERN } from '@/lib/brand'

afterEach(() => {
  cleanup()
  h.setPrefs.mockReset()
  h.prefs = { noiseRemoval: true }
  h.web = false
  h.mac = true
})

describe('VoiceSection', () => {
  it('shows noise removal on by default, and turning it off saves off', () => {
    render(<VoiceSection />)
    const sw = screen.getByTestId('voice-noise-removal')
    expect(sw.getAttribute('aria-checked')).toBe('true')
    expect(screen.getByText(/background noise like typing/)).toBeTruthy()
    fireEvent.click(sw)
    expect(h.setPrefs).toHaveBeenCalledWith({ noiseRemoval: false })
  })

  it('off says the full microphone goes out, echo cancellation kept', () => {
    h.prefs = { noiseRemoval: false }
    render(<VoiceSection />)
    expect(screen.getByTestId('voice-noise-removal').getAttribute('aria-checked')).toBe('false')
    expect(screen.getByText(/others hear your full microphone/)).toBeTruthy()
    expect(screen.getByText(/Echo cancellation and volume levelling stay on/)).toBeTruthy()
    fireEvent.click(screen.getByTestId('voice-noise-removal'))
    expect(h.setPrefs).toHaveBeenCalledWith({ noiseRemoval: true })
  })

  it('the web client says it applies in the desktop app', () => {
    h.web = true
    render(<VoiceSection />)
    expect(screen.getByText(new RegExp(`Applies to calls in the ${PRODUCT_NAME_PATTERN} desktop app`))).toBeTruthy()
  })

  it('search finds it under Voice', () => {
    expect(VOICE_MANIFEST).toEqual([expect.objectContaining({ id: 'voice.noise-removal', section: 'voice', label: 'Noise removal' })])
  })
})

describe('Instant self-view (0.47.8)', () => {
  it('is on by default in the Mac app (prefs saved before it existed too), and turning it off saves off', () => {
    render(<VoiceSection />)
    const sw = screen.getByTestId('voice-instant-self-view')
    expect(sw.getAttribute('aria-checked')).toBe('true')
    expect(screen.getByText(/straight from the camera, as macOS draws it/)).toBeTruthy()
    fireEvent.click(sw)
    expect(h.setPrefs).toHaveBeenCalledWith({ instantSelfView: false })
  })

  it('off says it shows as before, and turning it on saves on', () => {
    h.prefs = { noiseRemoval: true, instantSelfView: false }
    render(<VoiceSection />)
    expect(screen.getByTestId('voice-instant-self-view').getAttribute('aria-checked')).toBe('false')
    expect(screen.getByText(/your own camera shows as it did before/)).toBeTruthy()
    fireEvent.click(screen.getByTestId('voice-instant-self-view'))
    expect(h.setPrefs).toHaveBeenCalledWith({ instantSelfView: true })
  })

  it('on says so, and turning it off saves off', () => {
    h.prefs = { noiseRemoval: true, instantSelfView: true }
    render(<VoiceSection />)
    expect(screen.getByTestId('voice-instant-self-view').getAttribute('aria-checked')).toBe('true')
    expect(screen.getByText(/straight from the camera, as macOS draws it/)).toBeTruthy()
    fireEvent.click(screen.getByTestId('voice-instant-self-view'))
    expect(h.setPrefs).toHaveBeenCalledWith({ instantSelfView: false })
  })

  it('shows only in the Mac desktop app, where search finds it', () => {
    expect(instantSelfViewShown()).toBe(true)
    expect(VOICE_INSTANT_MANIFEST).toEqual([expect.objectContaining({ id: 'voice.instant-self-view', section: 'voice', label: 'Instant self-view' })])
    h.mac = false
    expect(instantSelfViewShown()).toBe(false)
    render(<VoiceSection />)
    expect(screen.queryByTestId('voice-instant-self-view')).toBeNull()
    cleanup()
    h.mac = true
    h.web = true
    expect(instantSelfViewShown()).toBe(false)
    render(<VoiceSection />)
    expect(screen.queryByTestId('voice-instant-self-view')).toBeNull()
  })
})
