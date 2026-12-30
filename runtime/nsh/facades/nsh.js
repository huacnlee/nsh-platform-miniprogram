// Static CommonJS facade for built-in NSH module `nsh`.
'use strict'

const { createFacade } = require('../browser-host.js')

module.exports = createFacade('nsh')
