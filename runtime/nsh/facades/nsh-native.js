// Static CommonJS facade for built-in NSH module `nsh/native`.
'use strict'

const { createFacade } = require('../browser-host.js')

module.exports = createFacade('nsh/native')
