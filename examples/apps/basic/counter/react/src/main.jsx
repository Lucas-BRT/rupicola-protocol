import React, { useState } from 'react';
import { createRoot } from 'react-dom/client';
import './style.css';

function Counter() {
  const [count, setCount] = useState(0);
  return (
    <main>
      <div className="header">
        <h1>Counter</h1>
        <span className="badge">{count === 0 ? 'idle' : 'active'}</span>
      </div>
      <section className="sheet" aria-label="Counter readout">
        <span className="kicker">Current count</span>
        <output aria-live="polite">{count}</output>
      </section>
      <div className="actions">
        <button className="primary" onClick={() => setCount((c) => c + 1)}>
          Increment
        </button>
        <button className="secondary" disabled={count === 0} onClick={() => setCount(0)}>
          Reset
        </button>
      </div>
    </main>
  );
}

createRoot(document.getElementById('root')).render(<Counter />);
