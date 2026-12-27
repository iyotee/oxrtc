// oxrtc's web interface: the login page (D58). The credential typed here is
// sent once to POST /api/login, which answers with an HttpOnly session
// cookie; this script never stores it. Standalone: common.js asks the API
// for its facts at once, which needs the session this page opens.
'use strict';

(function () {
  const $ = id => document.getElementById(id);

  /** Where to go once logged in: a page of this server only. */
  function next() {
    const asked = new URLSearchParams(location.search).get('next') || '';
    return /^([a-z]+\.html|[A-Za-z0-9_.-]+\/(publish)?)(\?[^#]*)?$/.test(asked) ? asked : 'index.html';
  }

  function mode() {
    const checked = document.querySelector('input[name="with"]:checked');
    return checked ? checked.value : 'token';
  }

  function show(which) {
    $('by-token').hidden = which !== 'token';
    $('by-password').hidden = which !== 'password';
    try { localStorage.setItem('oxrtc.login.with', which); } catch (_) { /* storage off */ }
  }

  /** One form only: no choice to show. */
  function hideChoice() {
    const choice = document.querySelector('fieldset.modes');
    if (choice) choice.hidden = true;
  }

  function fail(message) {
    const box = $('error');
    box.textContent = message;
    box.hidden = false;
  }

  async function submit(event) {
    event.preventDefault();
    $('error').hidden = true;
    const which = mode();
    const body = which === 'token'
      ? { token: $('token').value }
      : { username: $('username').value, password: $('password').value };
    if ((which === 'token' && !body.token) || (which === 'password' && !body.username)) {
      fail(which === 'token' ? 'Type the token.' : 'Type the user name and password.');
      return;
    }
    const button = $('submit');
    button.disabled = true;
    try {
      const response = await fetch('api/login', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(body),
        credentials: 'same-origin',
        cache: 'no-store',
      });
      if (response.ok) {
        // The cookie is SameSite=Strict: a page framed by another site
        // (api.frame_ancestors, D59) is not sent it, nor is a browser that
        // refuses cookies. Said here, rather than a login page shown again.
        const check = await fetch('api/login', { credentials: 'same-origin', cache: 'no-store' });
        const status = check.ok ? await check.json() : {};
        if (status.session) {
          location.replace(next());
          return;
        }
        fail(window.self !== window.top
          ? 'Signed in, but the browser sends this server no session in a page framed by another site: open it in a tab of its own.'
          : 'Signed in, but the browser keeps no session for this server: allow its cookies.');
        return;
      }
      if (response.status === 401) fail('Wrong credential.');
      else if (response.status === 429) {
        const wait = response.headers.get('Retry-After');
        fail('Too many failed logins from here: try again' + (wait ? ' in ' + wait + ' s.' : ' later.'));
      } else fail((await response.text()).trim() || 'The server answered ' + response.status + '.');
    } catch (error) {
      fail('The server did not answer: ' + error.message);
    } finally {
      button.disabled = false;
      $('token').value = '';
      $('password').value = '';
    }
  }

  document.addEventListener('DOMContentLoaded', async () => {
    // A session already open (a link of another site arrives without the
    // strict cookie) or nothing to log in to: straight on. Which forms the
    // server takes otherwise.
    let methods = ['token', 'password'];
    try {
      const response = await fetch('api/login', { credentials: 'same-origin', cache: 'no-store' });
      if (response.ok) {
        const status = await response.json();
        if (status.session || (Array.isArray(status.methods) && status.methods.length === 0)) {
          location.replace(next());
          return;
        }
        if (Array.isArray(status.methods)) methods = status.methods;
      }
    } catch (_) { /* both forms then */ }
    let saved = 'token';
    try { saved = localStorage.getItem('oxrtc.login.with') || 'token'; } catch (_) { /* storage off */ }
    if (!methods.includes(saved)) saved = methods[0] || 'token';
    if (methods.length === 1) hideChoice();
    for (const radio of document.querySelectorAll('input[name="with"]')) {
      radio.checked = radio.value === saved;
      radio.addEventListener('change', () => show(mode()));
    }
    show(mode());
    $('login').addEventListener('submit', submit);
    (mode() === 'token' ? $('token') : $('username')).focus();
  });
})();
