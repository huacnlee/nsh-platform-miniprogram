// Static CommonJS facade for built-in NSH module `nsh/base`.
'use strict'

const { createFacade } = require('../browser-host.js')

module.exports = createFacade('nsh/base')
