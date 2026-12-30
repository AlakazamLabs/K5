// The brand this run was asked to build in: K2_BRAND_DIR, or brand/k2 when it
// names none (as scripts/brand-values.mjs reads it). A test that guards a name
// compares the generated module with THIS brand's own file, so a module
// written for another brand is seen, and no test compares it with itself.

import { basename, resolve } from 'node:path'

const REPO = resolve(__dirname, '../../..')

/** The brand's folder, absolute. */
export const ASKED_BRAND_DIR = resolve(REPO, process.env.K2_BRAND_DIR || 'brand/k2')
/** Its id, which is the folder's name. */
export const ASKED_BRAND = basename(ASKED_BRAND_DIR)
