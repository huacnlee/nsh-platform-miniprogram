// Static CommonJS facade for built-in NSH module `nsh/host`.
'use strict'

const { createFacade } = require('../browser-host.js')

module.exports = createFacade('nsh/host')
