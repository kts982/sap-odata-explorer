// ── Status bar + global spinner ──
// Thin DOM helpers for the bottom status bar (left-side message, right-side
// elapsed-ms) and the top-of-screen progress spinner shown while invokes
// are in flight.

export function setStatus(msg) {
  document.getElementById('statusText').textContent = msg;
}

// An error for the status bar. The backend's message can carry a hint on
// further lines; the bar has room for the first line only, and the caller
// shows the whole text in the results area. A message that already names
// its kind ("Catalog error: …") gets no second "Error:" in front.
export function setErrorStatus(e) {
  const firstLine = String(e).split('\n')[0];
  setStatus(/^[A-Z][A-Za-z ]* error: /.test(firstLine) ? firstLine : 'Error: ' + firstLine);
}

export function setTime(ms) {
  document.getElementById('statusTime').textContent = ms ? `${ms}ms` : '';
}

export function showSpinner() {
  document.getElementById('globalSpinner').classList.remove('hidden');
}

export function hideSpinner() {
  document.getElementById('globalSpinner').classList.add('hidden');
}
