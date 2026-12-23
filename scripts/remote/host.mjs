import crypto from 'node:crypto'
import fs from 'node:fs'
import http from 'node:http'
import { homedir } from 'node:os'
import { join } from 'node:path'
import { WebSocketServer } from 'ws'
import { projectIndex } from './projects.mjs'
import { describeOpenCodeCompatibility } from './package/build/server/lib/opencode/compatibility.js'
import { createUrlAuthTokens } from './package/build/server/lib/ui-auth/url-auth-tokens.js'
import { parseSseEventEnvelope, sendMessageStreamWsEvent, sendMessageStreamWsHeartbeat } from './package/build/server/lib/event-stream/protocol.js'
import { createInterface } from 'node:readline'
import { pipeline } from 'node:stream/promises'
import { Readable } from 'node:stream'
import { startRelayHost } from './package/build/server/lib/relay/host-client.js'
import { createRelayIdentityRuntime } from './package/build/server/lib/relay/identity.js'
import { consumeRelayProof, hasRelayProvenance } from './package/build/server/lib/relay/provenance.js'

const file = process.argv[2]
process.stdout.on('error', () => process.exit(1))
process.umask(0o077)
const store = fs.existsSync(file) ? JSON.parse(fs.readFileSync(file, 'utf8')) : { keys: {}, devices: [] }
const save = () => {
  const temp = `${file}.${crypto.randomUUID()}`
  fs.writeFileSync(temp, JSON.stringify(store), { flag: 'wx', mode: 0o600 })
  fs.renameSync(temp, file)
}
const identity = await createRelayIdentityRuntime({
  crypto,
  relayKeyStore: {
    generation: () => 0,
    getOrCreate: async (key, generate) => store.keys[key] ??= await generate(),
  },
}).getRelayIdentity()
const relayUrl = 'wss://relay.openchamber.dev/ws'
const { serverId, hostEncPubJwk } = identity
const candidates = [{ type: 'relay', relayUrl, serverId, hostEncPubJwk }]
const random = () => crypto.randomBytes(32).toString('base64url')
const digest = value => crypto.createHash('sha256').update(value).digest('hex')
const streams = new Map()
const tickets = createUrlAuthTokens()
let connection = 'connecting'
let pairing = { phase: 'idle' }
const publish = () => {
  const link = pairing.phase === 'waiting'
    ? `openchamber://connect?v=2&p=${Buffer.from(JSON.stringify(pairing.payload)).toString('base64url')}`
    : undefined
  process.stdout.write(JSON.stringify({
    connection, link, devices: store.devices.map(({ id, name }) => ({ id, name })),
  }) + '\n')
}
const cancel = () => {
  if (pairing.phase === 'waiting') {
    clearTimeout(pairing.timer)
  }
  pairing = { phase: 'idle' }
  publish()
}
const command = line => {
  if (line === 'pair' && store.devices.length < 10) {
    cancel()
    const payload = { v: 2, pairingId: crypto.randomUUID(), secret: random(), candidates, serverId }
    pairing = { phase: 'waiting', payload, expires: Date.now() + 120000, timer: setTimeout(cancel, 120000) }
    publish()
  } else if (line === 'cancel') {
    cancel()
  } else if (line.startsWith('revoke:')) {
    const id = line.slice(7)
    store.devices = store.devices.filter(device => device.id !== id)
    tickets.revokeClient(id)
    save()
    for (const [controller, owner] of streams) {
      if (owner === id) {
        controller.abort()
      }
    }
    publish()
  }
}
const readBody = async req => {
  let body = ''
  req.setEncoding('utf8')
  for await (const chunk of req) {
    body += chunk
    if (body.length > 65536) {
      throw new RangeError()
    }
  }
  return JSON.parse(body)
}
const redeem = async (req, reply) => {
  const input = await readBody(req)
  if (pairing.phase !== 'waiting' || Date.now() >= pairing.expires ||
      input?.pairingId !== pairing.payload.pairingId || input.secret !== pairing.payload.secret) {
    return reply(400, { error: 'Invalid or expired pairing session' })
  }
  const clientToken = `oc_client_${random()}`
  const client = { id: crypto.randomUUID(), name: String(input.deviceName || input.clientLabel || 'Phone').slice(0, 48) }
  store.devices.push({ ...client, hash: digest(clientToken) })
  save()
  cancel()
  reply(200, { ok: true, server: { label: 'AI Coding' }, client, clientToken })
}

const allowed = {
  GET: /^\/api\/(?:info|event|location|config|vcs|project|worktree|agent|provider|model(?:\/default)?|form|permission\/request|session(?:\/[\w-]+(?:\/(?:message|context|permission|form|diff|inbox))?)?)$/,
  POST: /^\/api\/session(?:\/[\w-]+\/(?:prompt|interrupt|model|agent|view|(?:permission|form)\/[\w-]+\/reply))?$/,
}
const localService = () => {
  const service = JSON.parse(fs.readFileSync(process.argv[3], 'utf8'))
  const url = new URL(service.url)
  if (url.protocol !== 'http:' || !['127.0.0.1', 'localhost', '[::1]'].includes(url.hostname) || !service.password) {
    throw new Error('Local service unavailable')
  }
  return {
    origin: url.origin, version: service.version,
    authorization: `Basic ${Buffer.from(`opencode:${service.password}`).toString('base64')}`,
  }
}
const compatibility = version => describeOpenCodeCompatibility(version, 'external', false)
const sessionFields = ['id', 'parentID', 'projectID', 'location', 'subpath', 'title', 'agent', 'model',
  'cost', 'tokens', 'outcome', 'time', 'metadata', 'fork']
const sessionPage = (page, rootsOnly) => ({
  ...page,
  data: page.data.filter(row => !rootsOnly || !row.parentID || row.time?.archived).map(row => {
    const item = Object.fromEntries(sessionFields.filter(key => Object.hasOwn(row, key)).map(key => [key, row[key]]))
    if (row.revert?.messageID) {
      item.revert = { messageID: row.revert.messageID, partID: row.revert.partID }
    }
    return item
  }),
})
// Config documents can contain credentials in provider settings and MCP environments.
const phoneConfig = entries => entries.flatMap(({ type, path, info }) => {
  if (type !== 'document' || !info) {
    return []
  }
  const model = info.model
  const safe = typeof model?.providerID === 'string' && typeof model.model === 'string'
    ? { model: { providerID: model.providerID, model: model.model } } : {}
  return [{ type, path, info: safe }]
})
const handle = async (req, res) => {
  const reply = (code, data) => {
    res.writeHead(code, { 'content-type': 'application/json', 'cache-control': 'no-store' })
    res.end(JSON.stringify(data))
  }
  consumeRelayProof(req)
  if (!hasRelayProvenance(req)) {
    return reply(403, {})
  }
  const { pathname, searchParams } = new URL(req.url, 'http://localhost')
  if (req.method === 'GET' && pathname === '/health') {
    let version = null
    try {
      version = localService().version
    } catch {
      // Pairing can start while OpenCode is still starting.
    }
    return reply(200, { status: 'ok', serverId, openchamberVersion: '2.11.2',
      runtime: 'desktop', timestamp: new Date().toISOString(), compatibility: compatibility(version) })
  }
  if (req.method === 'POST' && pathname === '/api/client-auth/pairing/redeem') {
    return redeem(req, reply)
  }
  const token = /^Bearer (oc_client_[\w-]+)$/i.exec(req.headers.authorization || '')?.[1]
  const hash = token && digest(token)
  const device = hash && store.devices.find(item => item.hash === hash)
  if (!device) {
    return reply(401, { authenticated: false })
  }
  if (req.method === 'POST' && pathname === '/auth/url-token') {
    return reply(200, tickets.issue(device.id, 'events', { client: { id: device.id } }))
  }
  if (req.method === 'GET') {
    switch (pathname) {
      case '/auth/session': return reply(200, { authenticated: true, scope: 'client' })
      case '/api/fs/home': return reply(200, { home: homedir(), chatsRoot: join(homedir(), '.config', 'openchamber', 'chats') })
      case '/api/client-auth/connection/candidates': return reply(200, { label: 'AI Coding', serverId, candidates })
      case '/api/opencode/compatibility': return reply(200, compatibility(localService().version))
      case '/api/opencode/version': return reply(200, { version: localService().version })
    }
  }
  const projects = (req.method === 'GET' && ['/api/config/settings', '/api/git/worktrees'].includes(pathname)) ||
    (req.method === 'POST' && ['/api/git/project-worktrees', '/api/git/projects', '/api/fs/directory-stats'].includes(pathname))
  const health = pathname === '/api/opencode/health' && req.method === 'GET'
  const route = projects ? '/api/project' : health ? '/api/info' : pathname === '/api/global/event' ? '/api/event' : pathname
  if (!projects && (!Object.hasOwn(allowed, req.method) || !allowed[req.method].test(route))) {
    return reply(404, {})
  }
  const { origin, authorization } = localService()
  const header = req.headers['x-opencode-directory']
  if (header && !projects && /^\/api\/(location|config|form|permission\/request|agent|model|model\/default|provider|vcs)$/.test(route)) {
    let directory
    try {
      directory = decodeURIComponent(header)
    } catch {
      return reply(400, { error: 'Invalid directory' })
    }
    if (searchParams.has('location[directory]') && searchParams.get('location[directory]') !== directory) {
      return reply(400, { error: 'Conflicting directories' })
    }
    searchParams.set('location[directory]', directory)
  }
  const controller = new AbortController()
  streams.set(controller, device.id)
  res.on('close', () => controller.abort())
  try {
    const response = await fetch(`${origin}${route}${projects || health ? '' : '?' + searchParams}`, {
      method: projects ? 'GET' : req.method, redirect: 'error', signal: controller.signal,
      headers: {
        authorization,
        'content-type': 'application/json',
        accept: route === '/api/event' ? 'text/event-stream' : 'application/json',
      },
      body: !projects && req.method === 'POST' ? req : undefined, duplex: 'half',
    })
    if (health) {
      await response.body?.cancel()
      return reply(response.ok ? 200 : 503, { healthy: response.ok })
    }
    if (route === '/api/session' && req.method === 'GET' && response.ok) {
      return reply(200, sessionPage(await response.json(), req.headers['x-openchamber-roots-only'] === '1'))
    }
    if (route === '/api/config') {
      if (!response.ok) {
        await response.body?.cancel()
        return reply(response.status, { error: 'Workspace configuration unavailable' })
      }
      return reply(200, phoneConfig(await response.json()))
    }
    if (projects && response.ok) {
      const index = await projectIndex(await response.json(), controller.signal)
      if (pathname === '/api/config/settings') {
        return reply(200, { serverName: 'AI Coding', projects: index.projects, activeProjectId: index.projects[0]?.id })
      }
      if (req.method === 'GET') {
        return reply(200, await index.worktrees(searchParams.get('directory')))
      }
      const input = await readBody(req)
      const stats = pathname === '/api/fs/directory-stats'
      const directories = stats ? input.paths : input.directories
      if (!Array.isArray(directories) || directories.length > 200 || directories.some(d => typeof d !== 'string')) {
        return reply(400, {})
      }
      if (stats) {
        return reply(200, { results: directories.map(index.stat) })
      }
      if (pathname === '/api/git/projects') {
        return reply(200, { projects: directories.map(index.repository) })
      }
      const rows = []
      for (const directory of new Set(directories)) {
        controller.signal.throwIfAborted()
        rows.push({ directory, worktrees: await index.worktrees(directory) })
      }
      return reply(200, { projects: rows })
    }
    res.writeHead(response.status, {
      'content-type': response.headers.get('content-type') || 'application/json',
      'cache-control': 'no-store',
    })
    if (response.body) {
      await pipeline(response.body, res)
    } else {
      res.end()
    }
  } finally {
    streams.delete(controller)
  }
}
const server = http.createServer((req, res) => {
  handle(req, res).catch(error => {
    if (!res.headersSent) {
      res.writeHead(error instanceof SyntaxError ? 400 : error instanceof RangeError ? 413 : 502)
    }
    res.end()
  })
})
const events = new WebSocketServer({ noServer: true, maxPayload: 65536 })
const streamEvents = async (socket, device, scope, directory) => {
  const controller = new AbortController()
  streams.set(controller, device.id)
  socket.on('close', () => controller.abort())
  socket.on('error', () => controller.abort())
  controller.signal.addEventListener('abort', () => socket.terminate(), { once: true })
  const heartbeat = setInterval(() => sendMessageStreamWsHeartbeat(socket), 15000)
  try {
    const { origin, authorization } = localService()
    const url = new URL('/api/event', origin)
    if (directory) {
      url.searchParams.set('directory', directory)
    }
    const response = await fetch(url, {
      headers: { authorization, accept: 'text/event-stream' }, signal: controller.signal, redirect: 'error',
    })
    if (!response.ok || !response.body) {
      return
    }
    socket.send(JSON.stringify({ type: 'ready', scope }))
    let block = ''
    for await (const line of createInterface({ input: Readable.fromWeb(response.body), crlfDelay: Infinity })) {
      if (line) {
        block += `${line}\n`
        if (block.length > 16777216) {
          return
        }
        continue
      }
      const envelope = parseSseEventEnvelope(block)
      block = ''
      if (envelope) {
        sendMessageStreamWsEvent(socket, envelope.payload, {
          directory: envelope.directory || directory || 'global', eventId: envelope.eventId,
        })
      }
    }
  } finally {
    clearInterval(heartbeat)
    streams.delete(controller)
    controller.abort()
  }
}
server.on('upgrade', (req, socket, head) => {
  consumeRelayProof(req)
  const url = URL.parse(req.url, 'http://localhost')
  const ticket = tickets.find(url?.searchParams.get('oc_url_token'))
  const device = store.devices.find(item => item.id === ticket?.sessionToken)
  if (!hasRelayProvenance(req) || !device || !['/api/global/event/ws', '/api/event/ws'].includes(url.pathname)) {
    return socket.destroy()
  }
  const global = url.pathname === '/api/global/event/ws'
  events.handleUpgrade(req, socket, head, ws => {
    streamEvents(ws, device, global ? 'global' : 'directory', global ? undefined : url.searchParams.get('directory'))
      .catch(() => ws.terminate())
  })
})
server.listen(0, '127.0.0.1', () => {
  const relay = startRelayHost({
    relayUrl, identity, localPort: server.address().port,
    logger: { info() {}, warn() {}, error() {}, debug() {}, log() {} },
    onStatus: status => {
      connection = status.state
      publish()
    },
  })
  createInterface({ input: process.stdin }).on('line', command).on('close', () => {
    relay.stop()
    process.exit(0)
  })
  publish()
})
