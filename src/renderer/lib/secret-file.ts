// Is this a file for secrets, by its name? The server's own list for names
// (crates/k2-core/src/secret_paths.rs, `is_secret_rel`).

const KEY_NAMES = new Set(['id_rsa', 'id_dsa', 'id_ecdsa', 'id_ed25519'])
const KEY_EXTS = new Set(['pem', 'key', 'p12', 'pfx', 'keystore', 'jks', 'token'])
const LOGIN_FILES = new Set(['.netrc', '.npmrc', '.pypirc', '.git-credentials', 'credentials.json', '.credentials.json'])
const DIRS = new Set(['.auth', '.ssh', '.aws', '.gnupg', '.kube'])
const TAILS = ['.docker/config.json', '.config/gcloud/credentials.db', '.config/gcloud/access_tokens.db', '.config/gcloud/application_default_credentials.json', '.codex/auth.json', '.config/gh/hosts.yml']

export function isSecretFile(path: string): boolean {
  const parts = path.toLowerCase().split(/[/\\]/).filter((p) => p !== '' && p !== '.')
  const name = parts.pop()
  if (name === undefined) return false
  const whole = `/${[...parts, name].join('/')}`
  if (parts.some((d) => DIRS.has(d)) || TAILS.some((t) => whole.endsWith(`/${t}`))) return true
  if (name === '.env' || name === '.envrc' || name.startsWith('.env.')) return true
  if (KEY_NAMES.has(name) || LOGIN_FILES.has(name)) return true
  const dot = name.lastIndexOf('.')
  return dot > 0 && KEY_EXTS.has(name.slice(dot + 1))
}
