// One view of the NSH app at the frame the engine laid it out at
// (`node.f`), with its decoration (`node.s`), its drawing (`node.cv`, a
// picture), its text's lines (`node.t`), an input's field (`node.in`)
// and its children: this component again
// (`index.json`). Taps on views that take presses and scrolls of scroll
// views go to the page as `nsh` events, which bubble across the
// components' boundaries (`composed`) to the page's one listener.

Component({
  options: { addGlobalClass: false },
  // `page`: the root of a pushed screen's page, at the page's origin.
  properties: { node: Object, page: Boolean },
  lifetimes: {
    ready() {
      this._videoReady = true
      const node = this.data && this.data.node
      if (node && node.k === 'video' && node.vd) this.syncVideo(node.vd, true)
    },
    detached() {
      this._videoReady = false
      this._videoState = null
      this._videoCtx = null
      this._videoCtxId = null
    },
  },
  observers: {
    'node.vd'(vd) {
      if (this._videoReady) this.syncVideo(vd, false)
    },
  },
  methods: {
    send(detail) {
      this.triggerEvent('nsh', detail, { bubbles: true, composed: true })
    },
    syncVideo(vd, initial) {
      const node = this.data && this.data.node
      if (!node || node.k !== 'video' || !vd) {
        this._videoState = null
        return
      }
      /* global wx */
      if (typeof wx === 'undefined' || typeof wx.createVideoContext !== 'function') return
      const id = `nsh-v-${node.id}`
      if (!this._videoCtx || this._videoCtxId !== id) {
        this._videoCtx = wx.createVideoContext(id, this)
        this._videoCtxId = id
      }
      const ctx = this._videoCtx
      const src = vd.src || ''
      const paused = typeof vd.paused === 'boolean' ? vd.paused : !vd.autoplay
      const rate = typeof vd.rate === 'number' && vd.rate > 0 ? vd.rate : 1
      const prev = this._videoState
      this._videoState = { src, paused, rate }
      if (initial) {
        if (rate !== 1 && typeof ctx.playbackRate === 'function') ctx.playbackRate(rate)
        return
      }
      if (!prev || prev.src !== src) {
        if ((rate !== 1 || (prev && prev.rate !== rate)) && typeof ctx.playbackRate === 'function') {
          ctx.playbackRate(rate)
        }
        if (paused) {
          if (prev && typeof ctx.pause === 'function') ctx.pause()
        } else if (typeof ctx.play === 'function') {
          ctx.play()
        }
        return
      }
      if (prev.rate !== rate && typeof ctx.playbackRate === 'function') ctx.playbackRate(rate)
      if (prev.paused !== paused) {
        if (paused) {
          if (typeof ctx.pause === 'function') ctx.pause()
        } else if (typeof ctx.play === 'function') {
          ctx.play()
        }
      }
    },
    onTap() {
      this.send({ kind: 'onPress', id: this.data.node.id })
    },
    onLongPress() {
      this.send({ kind: 'onLongPress', id: this.data.node.id })
    },
    onTouchStart() {
      this.send({ kind: 'onPressIn', id: this.data.node.id })
    },
    onTouchEnd() {
      this.send({ kind: 'onPressOut', id: this.data.node.id })
    },
    onInput(e) {
      this.send({ kind: 'onChangeText', id: this.data.node.id, text: e.detail.value })
    },
    onConfirm(e) {
      this.send({ kind: 'onSubmitEditing', id: this.data.node.id, text: e.detail.value })
    },
    onFocus() {
      this.send({ kind: 'onFocus', id: this.data.node.id })
    },
    onBlur() {
      this.send({ kind: 'onBlur', id: this.data.node.id })
    },
    onScroll(e) {
      this.send({ kind: 'scroll', id: this.data.node.id, x: e.detail.scrollLeft, y: e.detail.scrollTop })
    },
    onVideoEnded() {
      this.send({ kind: 'onEnd', id: this.data.node.id })
    },
    onVideoError() {
      this.send({ kind: 'onError', id: this.data.node.id })
    },
  },
})
