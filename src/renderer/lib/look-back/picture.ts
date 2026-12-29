// The picture a person may save: the board, finished, drawn right here.

import { FORMS, drawBoard, type Form, type PictureLook } from './board'
import type { LookBackDoc } from './doc'

/** The saved picture has a few more pixels than the board has units. */
export const PICTURE_SCALE = 1.2

/** The finished board as a PNG. */
export async function makePicture(doc: LookBackDoc, look: PictureLook, form: Form): Promise<Blob> {
  const canvas = document.createElement('canvas')
  canvas.width = Math.round(FORMS[form].w * PICTURE_SCALE)
  canvas.height = Math.round(FORMS[form].h * PICTURE_SCALE)
  const c = canvas.getContext('2d')
  if (!c) throw new Error('The picture could not be drawn.')
  c.scale(PICTURE_SCALE, PICTURE_SCALE)
  drawBoard(c, doc, look, form)
  return new Promise((done, fail) => canvas.toBlob((b) => (b ? done(b) : fail(new Error('The picture could not be made.'))), 'image/png'))
}
