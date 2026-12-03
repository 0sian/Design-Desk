import { useState } from 'react';
import { syncApi } from '../lib/api';
import { syncSummary, useSyncStatus } from '../lib/hooks';
import { ConfirmButton, Field, PageHeader } from '../components/ui';

export function SyncPage() {
  const status = useSyncStatus();
  const [url, setUrl] = useState('https://desk.osianj.com');
  const [token, setToken] = useState('');
  const [busy, setBusy] = useState(false);
  const [needsConfirm, setNeedsConfirm] = useState(false);
  const [msg, setMsg] = useState<{ text: string; err?: boolean } | null>(null);

  const connect = async (replaceLocal = false) => {
    setBusy(true); setMsg(null);
    try {
      const r = await syncApi.connect(url, token, replaceLocal);
      if (r.action === 'needs_confirm') { setNeedsConfirm(true); return; }
      setNeedsConfirm(false); setToken('');
      setMsg({
        text: r.action === 'uploaded'
          ? "Connected. This device's data is now on the server."
          : `Connected. This device now has the server's data. Its previous data was saved to ${r.backup}.`,
      });
    } catch (e) {
      setMsg({ text: String(e), err: true });
    } finally { setBusy(false); }
  };

  const connected = !!status?.server_url;

  return (
    <div className="page narrow">
      <PageHeader
        title="Sync"
        subtitle="Keep your devices in step through your own server. Everything still works offline: changes wait on this device and sync once the server is reachable."
      />

      {connected ? (
        <section className="stack">
          <dl className="sync-facts">
            <dt>Server</dt><dd>{status.server_url}</dd>
            <dt>Status</dt><dd>{syncSummary(status)}</dd>
            {status.message && (<><dt>Details</dt><dd className={status.state === 'error' ? 'hint err' : ''}>{status.message}</dd></>)}
          </dl>
          <div className="sync-actions">
            <button className="btn primary" onClick={() => void syncApi.now()}>Sync now</button>
            <ConfirmButton label="Disconnect" onConfirm={() => void syncApi.disconnect()} />
          </div>
          <p className="hint">Disconnecting stops syncing. This device keeps its data; anything it hasn't sent yet stays only here.</p>
        </section>
      ) : (
        <section className="stack">
          <Field label="Server address">
            <input value={url} onChange={(e) => setUrl(e.target.value)} placeholder="https://desk.example.com" />
          </Field>
          <Field label="Token" hint="The secret set on the server (DD_TOKEN).">
            <input type="password" value={token} onChange={(e) => setToken(e.target.value)} autoComplete="off" />
          </Field>
          <p className="hint">
            The first device to connect uploads its data. Every device after that takes the server's copy instead;
            its own data is saved to a backup file first.
          </p>
          {needsConfirm ? (
            <div className="stack sync-warning">
              <p>
                The server already has data, and so does this device. Connecting replaces this device's projects, notes
                and ideas with the server's. A backup of this device's data is saved first.
              </p>
              <div className="sync-actions">
                <button className="btn danger" disabled={busy} onClick={() => void connect(true)}>Replace this device's data</button>
                <button className="btn" onClick={() => setNeedsConfirm(false)}>Cancel</button>
              </div>
            </div>
          ) : (
            <div><button className="btn primary" disabled={busy || !url.trim() || !token.trim()} onClick={() => void connect()}>{busy ? 'Connecting…' : 'Connect'}</button></div>
          )}
        </section>
      )}
      {msg && <p className={msg.err ? 'hint err' : 'hint'}>{msg.text}</p>}
    </div>
  );
}
