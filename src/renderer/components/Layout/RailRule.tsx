// The slim rail's short centred rule, where the open list has a line or a
// caption between two parts: under Home's pins (`pins`); in the Server view
// under the pins (`joined`, `section`) and over Active (`active`). Where each
// sits: pictures-rail.css.

export function RailRule({ place }: { place: 'pins' | 'joined' | 'section' | 'active' }): React.JSX.Element {
  return <span aria-hidden="true" data-rail-rule={place} className="block h-px w-5 flex-shrink-0 bg-[var(--color-divider)]" />
}
