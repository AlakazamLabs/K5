// For the browser checks' pages that hold the whole Layout, bundled with esbuild.

/** Vite's import.meta.glob: esbuild has none. Here it finds no file, as
 *  `Object(pattern)` has no entry by a path's name; a page that makes a file
 *  from a template stubs that itself. */
export const NO_GLOB = { 'import.meta.glob': 'Object' }
