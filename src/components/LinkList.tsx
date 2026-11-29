import { useRef, useState } from 'react';
import { db } from '../lib/api';
import { useRows } from '../lib/hooks';
import type { ProjectLink } from '../lib/types';
import { readImage } from '../lib/util';
import { Badge, ConfirmButton, Empty, ExtLink, Modal, Select } from './ui';

type Fields = Pick<ProjectLink, 'type' | 'title' | 'url' | 'note' | 'screenshot'>;

function LinkForm({ initial, types, onSubmit, onCancel, submitLabel }: {
  initial: Fields;
  types: readonly string[]; onSubmit: (v: Fields) => void;
  onCancel?: () => void; submitLabel: string;
}) {
  const [f, setF] = useState(initial);
  const set = (k: keyof typeof f) => (v: string) => setF((p) => ({ ...p, [k]: v }));
  const fileRef = useRef<HTMLInputElement>(null);
  const [err, setErr] = useState('');
  const attach = async (file: File) => {
    try { setErr(''); set('screenshot')(await readImage(file, 1400)); } catch (x) { setErr((x as Error).message); }
  };
  const ok = f.url.trim() || f.title.trim();
  return (
    <form
      className="link-form"
      onPaste={(e) => {
        const file = Array.from(e.clipboardData.files).find((x) => x.type.startsWith('image/'));
        if (file) { e.preventDefault(); void attach(file); }
      }}
      onSubmit={(e) => { e.preventDefault(); if (ok) { onSubmit({ ...f, title: f.title.trim() || f.url.trim() }); if (!onCancel) setF(initial); } }}
    >
      <Select value={f.type || types[0]} onChange={set('type')} options={types} />
      <input placeholder="Title" value={f.title} onChange={(e) => set('title')(e.target.value)} />
      <input placeholder="URL" value={f.url} onChange={(e) => set('url')(e.target.value)} />
      <input className="grow" placeholder="Note (optional)" value={f.note} onChange={(e) => set('note')(e.target.value)} />
      {f.screenshot ? (
        <span className="shot-attached">
          Screenshot attached
          <button type="button" className="btn ghost sm" onClick={() => set('screenshot')('')}>Remove</button>
        </span>
      ) : (
        <button type="button" className="btn sm" onClick={() => fileRef.current?.click()} title="Choose an image, or paste one while typing here">Attach screenshot</button>
      )}
      <input
        ref={fileRef} type="file" accept="image/*" hidden
        onChange={(e) => { const file = e.target.files?.[0]; e.target.value = ''; if (file) void attach(file); }}
      />
      {err && <span className="hint err">{err}</span>}
      <button className="btn primary sm" disabled={!ok}>{submitLabel}</button>
      {onCancel && <button type="button" className="btn sm" onClick={onCancel}>Cancel</button>}
    </form>
  );
}

/** Links with notes, used for both research references and project assets. */
export function LinkList({ projectId, kind, types, empty }: {
  projectId: number; kind: 'research' | 'asset'; types: readonly string[]; empty: string;
}) {
  const { rows, reload } = useRows<ProjectLink>('project_links', { project_id: projectId, kind }, ['-created_at']);
  const [editing, setEditing] = useState<number | null>(null);
  const [viewing, setViewing] = useState<ProjectLink | null>(null);

  return (
    <div className="stack">
      <LinkForm
        initial={{ type: types[0], title: '', url: '', note: '', screenshot: '' }}
        types={types}
        submitLabel="Add"
        onSubmit={async (v) => { await db.insert('project_links', { ...v, project_id: projectId, kind }); void reload(); }}
      />
      {rows && rows.length === 0 && <Empty title={empty} />}
      <ul className="rows">
        {rows?.map((l) =>
          editing === l.id ? (
            <li key={l.id}>
              <LinkForm
                initial={l} types={types} submitLabel="Save"
                onCancel={() => setEditing(null)}
                onSubmit={async (v) => { await db.update('project_links', l.id, v); setEditing(null); void reload(); }}
              />
            </li>
          ) : (
            <li key={l.id} className="row-item">
              <div className="grow">
                <div className="row-title">
                  {l.url ? <ExtLink url={l.url}>{l.title}</ExtLink> : l.title}
                  {l.type && <Badge>{l.type}</Badge>}
                </div>
                {l.url && l.title !== l.url && <div className="muted small">{l.url}</div>}
                {l.note && <p className="note">{l.note}</p>}
              </div>
              {l.screenshot && <button className="btn sm" onClick={() => setViewing(l)}>View screenshot</button>}
              <button className="btn ghost sm" onClick={() => setEditing(l.id)}>Edit</button>
              <ConfirmButton onConfirm={async () => { await db.remove('project_links', l.id); void reload(); }} />
            </li>
          ),
        )}
      </ul>
      {viewing && (
        <Modal title={viewing.title} wide onClose={() => setViewing(null)}>
          <img className="shot-view" src={viewing.screenshot} alt={`Screenshot: ${viewing.title}`} />
          {viewing.note && <p className="note">{viewing.note}</p>}
        </Modal>
      )}
    </div>
  );
}
