// The app of a Native Shell Mini Program (nsh-platform-miniprogram): its
// one page runs the NSH app (`pages/index`), and foreground/background
// lifecycle events are forwarded to the running engine.

'use strict'

const { running } = require('./nsh/nsh-mp.js')

/* global App */
App({
  onShow() {
    const app = running()
    if (app && typeof app.lifecycle === 'function') app.lifecycle('active')
  },
  onHide() {
    const app = running()
    if (app && typeof app.lifecycle === 'function') app.lifecycle('background')
  },
})
