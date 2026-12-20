// Your own desktop sounds on one server (0.47.7), as rows of a settings card:
// sound for every agent there, what makes a sound, which sound and how loud.
// The same rows in Settings → Notifications (the window's server) and in Your
// Settings → Notifications (any server you're signed in to). The server keeps
// them with your login; the caller sends each change (`notify/prefs`) and
// hands the answer back as `sound`.

import { useCallback, useEffect, useRef, useState } from 'react'
import { Button, Segmented, Slider, Toggle } from '@/components/ui'
import { previewCompletionSound } from '@/lib/completion-sound'
import { COMPLETION_SOUNDS } from '@/lib/completion-sound-options'
import { useSettingsStore } from '@/stores/settings'
import { SaveError, SaveNote, SettingDropdown, SettingRow, type SaveState } from '../controls/SettingControls'
import type { NotifySound, SoundChange, SoundWhen } from './notify-api'

/** The slider rests this long before it is saved. */
export const MY_VOLUME_SAVE_DELAY_MS = 400

const WHEN_LABELS: Record<SoundWhen, string> = {
  done: 'An agent finishes',
  both: 'An agent finishes or needs me',
  needs_you: 'Only when an agent needs me',
}

/** The dropdown's "not chosen" value (an option's value is never empty). */
const FOLLOW = 'shared'

function soundName(id: string): string {
  return (COMPLETION_SOUNDS.find((s) => s.id === id)?.label ?? id).replace(/ \(default\)$/, '')
}

/** Your sounds on a server in one line: "Sound on for every agent · when an
 *  agent finishes · Chime". Agents you chose for yourself may differ. */
export function mySoundsSummary(s: NotifySound): string {
  const when = WHEN_LABELS[s.when ?? 'done']
  return [
    s.all === null ? 'Sounds as this server’s admins set them' : s.all ? 'Sound on for every agent' : 'Sound off for every agent',
    s.when === 'needs_you' ? `${when.charAt(0).toLowerCase()}${when.slice(1)}` : `when ${when.charAt(0).toLowerCase()}${when.slice(1)}`,
    soundName(s.tone ?? s.shared.tone),
  ].join(' · ')
}

export function MySoundRows({
  sound,
  busy,
  onChange,
  save = 'idle',
}: {
  sound: NotifySound
  busy: boolean
  onChange: (change: SoundChange) => void
  /** The last change's outcome. */
  save?: SaveState
}): React.JSX.Element {
  const tone = sound.tone ?? sound.shared.tone
  const { volume, drag } = useRestingVolume(sound.volume ?? sound.shared.volume, typeof save === 'object' ? save : null, onChange)
  return (
    <>
      <SettingRow
        settingId="notifications.sound-all"
        testId="my-sound-all"
        label="Sound for every agent"
        hint="Includes agents added later, and replaces your choice for each agent below. Default follows what this server’s admins set."
        below={typeof save === 'object' ? <SaveError state={save} /> : undefined}
      >
        <SaveNote state={save} />
        <Segmented<'default' | 'on' | 'off'>
          aria-label="Sound for every agent"
          // Choosing drops the choices per agent, so the arrows only move.
          activation="manual"
          value={sound.all === null ? 'default' : sound.all ? 'on' : 'off'}
          disabled={busy}
          options={[
            { value: 'default', label: 'Default' },
            { value: 'on', label: 'All on' },
            { value: 'off', label: 'All off' },
          ]}
          onChange={(v) => onChange({ all: v === 'default' ? null : v === 'on' })}
        />
      </SettingRow>
      <SettingRow
        settingId="notifications.sound-when"
        testId="my-sound-when"
        label="Make a sound when"
        hint="Never for an agent you’re looking at."
      >
        <SettingDropdown
          value={sound.when ?? 'done'}
          ariaLabel="Make a sound when"
          disabled={busy}
          options={(['done', 'both', 'needs_you'] as const).map((w) => ({ value: w, label: WHEN_LABELS[w] }))}
          onChange={(v) => onChange({ when: v as SoundWhen })}
        />
      </SettingRow>
      <SettingRow settingId="notifications.sound-tone" testId="my-sound-tone" label="Sound">
        <SettingDropdown
          value={sound.tone ?? FOLLOW}
          ariaLabel="Sound"
          disabled={busy}
          options={[
            { value: FOLLOW, label: `Default (${soundName(sound.shared.tone)})` },
            ...COMPLETION_SOUNDS.map((s) => ({ value: s.id, label: soundName(s.id) })),
          ]}
          onChange={(v) => onChange({ tone: COMPLETION_SOUNDS.find((s) => s.id === v)?.id ?? null })}
        />
        <Button variant="quiet" onClick={() => previewCompletionSound(tone, volume)}>
          Preview
        </Button>
      </SettingRow>
      <SettingRow settingId="notifications.sound-volume" testId="my-sound-volume" label="Volume">
        {sound.volume !== null ? (
          <Button variant="quiet" aria-label="Reset the volume to the default" disabled={busy} onClick={() => onChange({ volume: null })}>
            Reset
          </Button>
        ) : null}
        <Slider
          min={0}
          max={100}
          step={1}
          value={volume}
          disabled={busy}
          aria-label="Volume"
          onChange={(e) => drag(parseInt(e.target.value, 10))}
          className="w-40"
        />
        <span className="w-12 text-right type-hint tabular-nums text-[var(--color-text-secondary)]">{volume}%</span>
      </SettingRow>
    </>
  )
}

/** The slider moves at once; the server hears where it came to rest. */
function useRestingVolume(
  saved: number,
  /** The last refusal: a new one each time, so a second in a row counts. */
  refused: object | null,
  onChange: (c: SoundChange) => void,
): { volume: number; drag: (v: number) => void } {
  const [draft, setDraft] = useState<number | null>(null)
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null)
  const pending = useRef<number | null>(null)
  const send = useRef(onChange)
  send.current = onChange
  const flush = useCallback(() => {
    if (timer.current) clearTimeout(timer.current)
    timer.current = null
    const v = pending.current
    pending.current = null
    if (v !== null) send.current({ volume: v })
  }, [])
  // The saved value is the truth again once it changes, or the server
  // refused the new one.
  useEffect(() => {
    if (pending.current === null) setDraft(null)
  }, [saved, refused])
  // Closing the page mid-drag keeps where it was left.
  useEffect(() => flush, [flush])
  const drag = useCallback(
    (v: number) => {
      if (!Number.isFinite(v)) return
      setDraft(v)
      pending.current = v
      if (timer.current) clearTimeout(timer.current)
      timer.current = setTimeout(flush, MY_VOLUME_SAVE_DELAY_MS)
    },
    [flush],
  )
  return { volume: draft ?? saved, drag }
}

/** This computer only: off keeps it quiet, whatever the choices are. */
export function SoundsHereRow(): React.JSX.Element {
  const on = useSettingsStore((s) => s.soundsHere)
  const setSoundsHere = useSettingsStore((s) => s.setSoundsHere)
  return (
    <SettingRow
      settingId="notifications.sounds-here"
      testId="sounds-here"
      label="Agent sounds on this computer"
      hint="Off keeps this computer quiet. Your choices stay as they are on your other computers."
    >
      <Toggle checked={on} aria-label="Agent sounds on this computer" onChange={setSoundsHere} />
    </SettingRow>
  )
}
