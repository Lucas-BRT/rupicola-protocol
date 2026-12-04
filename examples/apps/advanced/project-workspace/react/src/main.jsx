import React, { useState, useEffect, useRef } from 'react';
import { createRoot } from 'react-dom/client';
import './style.css';

const statuses = ['Planned', 'In progress', 'Completed'];
const defaults = {
  name: 'Project workspace',
  dark: false,
  compact: false,
  projects: [
    { id: '1', name: 'Website refresh', status: 'In progress', progress: 65 },
    { id: '2', name: 'Customer interviews', status: 'Planned', progress: 10 },
    { id: '3', name: 'Release checklist', status: 'Completed', progress: 100 },
  ],
};

function load() {
  try {
    const v = JSON.parse(localStorage.getItem('react-workspace'));
    if (v && Array.isArray(v.projects)) return v;
  } catch {}
  return defaults;
}

function App() {
  const [data, setData] = useState(load);
  const [page, setPage] = useState('Overview');
  const [query, setQuery] = useState('');
  const [filter, setFilter] = useState('all');
  const [draft, setDraft] = useState(null);
  const [name, setName] = useState(data.name);
  const [compact, setCompact] = useState(data.compact);
  const [notice, setNotice] = useState('');
  const dialog = useRef(null);
  const opener = useRef(null);

  useEffect(() => {
    document.documentElement.classList.toggle('dark', data.dark);
    try {
      localStorage.setItem('react-workspace', JSON.stringify(data));
    } catch {
      setNotice('Could not save to this browser.');
    }
  }, [data]);

  useEffect(() => {
    if (draft && !dialog.current.open) {
      dialog.current.showModal();
      dialog.current.querySelector('[name="name"]').focus();
    }
  }, [draft]);

  function edit(p, e) {
    opener.current = e.currentTarget;
    setDraft(p ? { ...p } : { id: null, name: '', status: 'Planned', progress: 0 });
  }

  function save(e) {
    e.preventDefault();
    const trimmed = draft.name.trim();
    if (!trimmed) {
      e.currentTarget.elements.name.setCustomValidity('Enter a project name.');
      e.currentTarget.elements.name.reportValidity();
      return;
    }
    const p = { ...draft, name: trimmed, id: draft.id ?? crypto.randomUUID() };
    setData((d) => ({
      ...d,
      projects: draft.id ? d.projects.map((x) => (x.id === draft.id ? p : x)) : [...d.projects, p],
    }));
    dialog.current.close();
  }

  const visible = data.projects.filter(
    (p) =>
      p.name.toLowerCase().includes(query.trim().toLowerCase()) &&
      (filter === 'all' || p.status === filter),
  );

  return (
    <>
      <header>
        <div>
          <h1>{data.name}</h1>
        </div>
        <button aria-pressed={data.dark} onClick={() => setData((d) => ({ ...d, dark: !d.dark }))}>
          {data.dark ? 'Light theme' : 'Dark theme'}
        </button>
      </header>
      <nav aria-label="Workspace pages">
        {['Overview', 'Projects', 'Settings'].map((p) => (
          <button
            key={p}
            data-page={p.toLowerCase()}
            aria-current={page === p ? 'page' : undefined}
            onClick={() => {
              setPage(p);
              setNotice('');
            }}
          >
            {p}
          </button>
        ))}
      </nav>
      <main>
        {notice && <p role="status">{notice}</p>}
        {page === 'Overview' && (
          <section>
            <div className="section-heading">
              <h2>Overview</h2>
            </div>
            <div className="metrics">
              <div>
                <span>Projects</span>
                <strong>{data.projects.length}</strong>
              </div>
              <div>
                <span>In progress</span>
                <strong>{data.projects.filter((p) => p.status === 'In progress').length}</strong>
              </div>
              <div>
                <span>Completed</span>
                <strong>{data.projects.filter((p) => p.status === 'Completed').length}</strong>
              </div>
            </div>
            <h3>Recent projects</h3>
            <ul className="recent">
              {data.projects.length ? (
                data.projects
                  .slice(-5)
                  .reverse()
                  .map((p) => (
                    <li key={p.id}>
                      {p.name} — {p.status}
                    </li>
                  ))
              ) : (
                <li>No projects yet. Add a project.</li>
              )}
            </ul>
          </section>
        )}
        {page === 'Projects' && (
          <section>
            <div className="section-heading">
              <h2>Projects</h2>
              <button id="new-project" className="primary" onClick={(e) => edit(null, e)}>
                Add project
              </button>
            </div>
            <div className="filters">
              <label>
                Search projects
                <input
                  type="search"
                  value={query}
                  onChange={(e) => setQuery(e.target.value)}
                  placeholder="Search by name"
                />
              </label>
              <label>
                Status
                <select value={filter} onChange={(e) => setFilter(e.target.value)}>
                  <option value="all">All statuses</option>
                  {statuses.map((s) => (
                    <option key={s}>{s}</option>
                  ))}
                </select>
              </label>
            </div>
            <p id="result-count" role="status">
              {visible.length} of {data.projects.length} projects
            </p>
            <div className="table-wrap">
              <table>
                <thead>
                  <tr>
                    <th>Project</th>
                    <th>Status</th>
                    <th>Progress</th>
                    <th>Actions</th>
                  </tr>
                </thead>
                <tbody className={data.compact ? 'compact' : ''}>
                  {visible.map((p) => (
                    <tr key={p.id}>
                      <td>{p.name}</td>
                      <td>{p.status}</td>
                      <td>
                        <progress max="100" value={p.progress} aria-label={`${p.name} progress`} />{' '}
                        {p.progress}%
                      </td>
                      <td>
                        <button aria-label={`Edit ${p.name}`} onClick={(e) => edit(p, e)}>
                          Edit
                        </button>{' '}
                        <button
                          aria-label={`Delete ${p.name}`}
                          onClick={() => {
                            if (confirm(`Delete ${p.name}?`)) {
                              setData((d) => ({
                                ...d,
                                projects: d.projects.filter((x) => x.id !== p.id),
                              }));
                            }
                          }}
                        >
                          Delete
                        </button>
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
            {!visible.length && <p>No projects match your filters.</p>}
          </section>
        )}
        {page === 'Settings' && (
          <section>
            <h2>Settings</h2>
            <form
              className="sheet"
              onSubmit={(e) => {
                e.preventDefault();
                if (!name.trim()) {
                  e.currentTarget.elements.workspace.setCustomValidity('Enter a workspace name.');
                  e.currentTarget.elements.workspace.reportValidity();
                  return;
                }
                setData((d) => ({ ...d, name: name.trim(), compact }));
                setNotice('Settings saved.');
              }}
            >
              <label>
                Workspace name
                <input
                  name="workspace"
                  required
                  maxLength="60"
                  value={name}
                  onChange={(e) => {
                    e.target.setCustomValidity('');
                    setName(e.target.value);
                  }}
                />
              </label>
              <label className="check">
                <input
                  type="checkbox"
                  checked={compact}
                  onChange={(e) => setCompact(e.target.checked)}
                />{' '}
                Compact project list
              </label>
              <button className="primary">Save settings</button>
            </form>
            <details>
              <summary>About local data</summary>
              <p>Projects and settings are stored in this browser.</p>
            </details>
          </section>
        )}
      </main>
      <dialog
        ref={dialog}
        onClose={() => {
          setDraft(null);
          opener.current?.focus();
        }}
      >
        {draft && (
          <form onSubmit={save}>
            <div className="section-heading">
              <h2>{draft.id ? 'Edit project' : 'Add project'}</h2>
              <button
                type="button"
                aria-label="Close dialog"
                onClick={() => dialog.current.close()}
              >
                ×
              </button>
            </div>
            <label>
              Project name
              <input
                name="name"
                required
                maxLength="100"
                autoFocus
                value={draft.name}
                onChange={(e) => {
                  e.target.setCustomValidity('');
                  setDraft({ ...draft, name: e.target.value });
                }}
              />
            </label>
            <label>
              Status
              <select
                value={draft.status}
                onChange={(e) => setDraft({ ...draft, status: e.target.value })}
              >
                {statuses.map((s) => (
                  <option key={s}>{s}</option>
                ))}
              </select>
            </label>
            <label>
              Progress
              <input
                type="range"
                min="0"
                max="100"
                step="5"
                value={draft.progress}
                onChange={(e) => setDraft({ ...draft, progress: Number(e.target.value) })}
              />
              <output>{draft.progress}%</output>
            </label>
            <div className="actions">
              <button type="button" onClick={() => dialog.current.close()}>
                Cancel
              </button>
              <button type="submit" className="primary">
                Save project
              </button>
            </div>
          </form>
        )}
      </dialog>
    </>
  );
}

createRoot(document.getElementById('root')).render(<App />);
