// What people call a workspace's primary session (Sessions in the Thread):
// its agent's own name, the one the Thread header shows under the agent's
// picture; "Primary" only while no name is known. A leaf module, so the
// title bar's store can use it without pulling in the Sessions model.

export const PRIMARY_FALLBACK = 'Primary'

export function primaryLabel(name: string | null | undefined): string {
  return name?.trim() || PRIMARY_FALLBACK
}
