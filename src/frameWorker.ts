import { parseFrames } from './frameData'
self.onmessage = async ({ data }: { data: File }) => {
  try {
    if (data.size > 16 * 1024 * 1024) throw Error('frameSize')
    self.postMessage({ file: parseFrames(await data.text(), data.name) })
  } catch (e) {
    self.postMessage({
      error:
        e instanceof Error &&
        ['frameFormat', 'frameMultiple', 'frameSize', 'insufficientFrames'].includes(e.message)
          ? e.message
          : 'frameRead',
    })
  }
}
