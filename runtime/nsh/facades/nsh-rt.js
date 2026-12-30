// Static CommonJS facade for built-in NSH module `nsh:rt`.
'use strict'

const { createFacade } = require('../browser-host.js')

module.exports = createFacade('nsh:rt')
