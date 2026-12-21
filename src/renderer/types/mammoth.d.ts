declare module 'mammoth' {
  interface ConvertResult {
    value: string
    messages: Array<{ type: string; message: string }>
  }

  interface ConvertOptions {
    arrayBuffer?: ArrayBuffer
    buffer?: Buffer
    path?: string
  }

  interface HtmlOptions {
    /** Read the style map embedded in the file (mammoth's default: true). */
    includeEmbeddedStyleMap?: boolean
  }

  function convertToHtml(options: ConvertOptions, html?: HtmlOptions): Promise<ConvertResult>
  function convertToMarkdown(options: ConvertOptions): Promise<ConvertResult>
  function extractRawText(options: ConvertOptions): Promise<ConvertResult>

  export default {
    convertToHtml,
    convertToMarkdown,
    extractRawText,
  }
}
