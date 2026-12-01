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
    return /^[a-z]+\.html(\?[^#]*)?$/.test(asked) ? asked : 'index.html';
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
        location.replace(next());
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
    // A session already open (a link of another site, which the strict
    // cookie does not follow): straight on.
    try {
      const response = await fetch('api', { credentials: 'same-origin', cache: 'no-store' });
      if (response.ok) {
        location.replace(next());
        return;
      }
    } catch (_) { /* the form then */ }
    let saved = 'token';
    try { saved = localStorage.getItem('oxrtc.login.with') || 'token'; } catch (_) { /* storage off */ }
    for (const radio of document.querySelectorAll('input[name="with"]')) {
      radio.checked = radio.value === saved;
      radio.addEventListener('change', () => show(mode()));
    }
    show(mode());
    $('login').addEventListener('submit', submit);
    (mode() === 'token' ? $('token') : $('username')).focus();
  });
})();
