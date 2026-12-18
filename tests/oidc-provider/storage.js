// Single-process loopback fixture only. See panva/node-oidc-provider v9.16.1 example/my_adapter.js
import { DatabaseSync } from 'node:sqlite'
export function storage(path) {
  const db = new DatabaseSync(path)
  db.exec(`CREATE TABLE IF NOT EXISTS records(
    model TEXT, id TEXT, data TEXT, expiry INTEGER, PRIMARY KEY(model,id))`)
  const now = () => Math.floor(Date.now()/1000)
  class Adapter {
    constructor(name) { this.name = name }
    upsert(id, payload, ttl) {
      db.prepare('INSERT OR REPLACE INTO records VALUES (?,?,?,?)')
        .run(this.name,id,JSON.stringify(payload),typeof ttl === 'number' ? now()+ttl : null)
    }
    lookup(field,value) {
      const row = db.prepare(`SELECT data FROM records WHERE model=? AND ${field}=?
        AND (expiry IS NULL OR expiry>?)`).get(this.name,value,now())
      return row && JSON.parse(row.data)
    }
    find(id) { return this.lookup('id',id) }
    findByUid(uid) { return this.lookup("json_extract(data,'$.uid')",uid) }
    findByUserCode(code) { return this.lookup("json_extract(data,'$.userCode')",code) }
    consume(id) {
      db.prepare("UPDATE records SET data=json_set(data,'$.consumed',?) WHERE model=? AND id=?")
        .run(now(),this.name,id)
    }
    destroy(id) { db.prepare('DELETE FROM records WHERE model=? AND id=?').run(this.name,id) }
    revokeByGrantId(id) {
      db.prepare("DELETE FROM records WHERE json_extract(data,'$.grantId')=?").run(id)
    }
  }
  return {Adapter, methods:new Adapter('Provenance'), settings:new Adapter('Settings')}
}
