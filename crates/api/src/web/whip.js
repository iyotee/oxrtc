// The browser as a camera, the WHIP side (IETF WHIP, RFC 9725): one
// publisher that sends a MediaStream to a WHIP endpoint and keeps sending it.
// Plain script, no framework, no dependency on the other pages' code (it needs
// whip_parts.js first), so that the test can run these very files against
// another server's endpoint.
//
// The exchange: one offer made after ICE gathering (at most `gatherMs`), POSTed
// as `application/sdp`; the answer is the body; `Location` names the session
// (relative or absolute, resolved against the endpoint) and is DELETEd at the
// end; a candidate gathered after the offer is PATCHed (RFC 8840) when the
// server says `Accept-Patch`; a lost connection is dialled again with a
// growing pause, with the same stream and never two sessions at once.
//
// Everything the server writes is handed back as text, never as markup.
'use strict';

(function () {
  const { rejectedKinds, mimeOf, backoffMs, orderCodecs, offeredCodecs, reorderOffer, hintFor, sdpFragment, icePwd, summarise } = window.OXWhip;
  /** ICE gathering is waited for this long, then the offer goes with what was found. */
  const GATHER_MS = 2000;
  /** A connection that has not come up this long after the answer is given up. */
  const CONNECT_MS = 15000;
  /** A `disconnected` connection that does not come back within this is given up. */
  const DISCONNECT_MS = 5000;
  /** A session that stayed up this long is not counted as a failure of the one before. */
  const STABLE_MS = 10000;
  /** The largest answer read: no real one comes near it. */
  const MAX_ANSWER = 64 * 1024;

  /** A refusal or a failure, with what the person can do about it. */
  class PublishError extends Error {
    constructor(status, message, hint, fatal) {
      super(message);
      this.name = 'PublishError';
      this.status = status;
      this.hint = hint || '';
      this.fatal = fatal !== false;
    }
  }

  /** One sleep that `signal` cuts short. */
  function pause(ms, signal) {
    return new Promise(resolve => {
      const timer = setTimeout(resolve, ms);
      signal.addEventListener('abort', () => { clearTimeout(timer); resolve(); }, { once: true });
    });
  }

  /**
   * Publishes a MediaStream to a WHIP endpoint.
   *
   *   const publisher = new OXWhip.WhipPublisher('api/webrtc?dst=cam', { video: { codec: 'video/H264' } });
   *   await publisher.start(stream);   // resolves once publishing, rejects on a refusal
   *   publisher.stop();
   *
   * Options: `iceServers`, `gatherMs`, `headers` (sent to the endpoint's own
   * origin only), `video` and `audio` (`{ codec: <MIME type or null>,
   * maxBitrate: <bit/s or 0> }`), `reconnect` (default true), `onstate(state,
   * detail)` with `connecting`, `publishing`, `retrying`, `failed`,
   * `stopped`, and `onerror(error)` for every failure, retried or not.
   */
  class WhipPublisher {
    constructor(endpoint, options) {
      this.url = new URL(endpoint, document.baseURI);
      this.options = Object.assign({ iceServers: [], gatherMs: GATHER_MS, reconnect: true, video: {}, audio: {} }, options || {});
      this.state = 'idle';
      this.stream = null;
      this.pc = null;
      this.resource = null;
      this.attempts = 0;
      this.previousStats = null;
      this.abort = new AbortController();
      this.pending = [];
      this.canPatch = false;
      this.rejected = [];
      this.posted = false;
      this.patching = Promise.resolve();
      this.senders = [];
      this.munge = {};
      this.skip = null;
    }

    /** Request headers: the credential only for the endpoint's own origin. */
    headers(extra) {
      const own = this.url.origin === location.origin;
      return Object.assign({}, own ? this.options.headers : {}, extra || {});
    }

    setState(state, detail) {
      this.state = state;
      if (typeof this.options.onstate === 'function') this.options.onstate(state, detail || '');
    }

    /** Starts sending `stream`; resolves when the first session is up. */
    start(stream) {
      if (this.state !== 'idle' && this.state !== 'stopped' && this.state !== 'failed') throw new Error('already started');
      this.stream = stream;
      this.abort = new AbortController();
      this.attempts = 0;
      this.setState('connecting');
      return new Promise((resolve, reject) => {
        this.first = { resolve, reject };
        this.run().catch(error => this.finish(error));
      });
    }

    finish(error) {
      if (this.first) {
        const first = this.first;
        this.first = null;
        if (error) first.reject(error); else first.resolve();
      }
    }

    /** One session after another until stopped or refused. */
    async run() {
      const signal = this.abort.signal;
      while (!signal.aborted) {
        const begun = performance.now();
        try {
          await this.connect();
          this.finish(null);
          await this.lost;
          if (signal.aborted) break;
          throw new PublishError(0, 'The connection to the server was lost.', '', false);
        } catch (error) {
          if (signal.aborted) break;
          const failure = error instanceof PublishError ? error : new PublishError(0, error.message || String(error), '', false);
          if (typeof this.options.onerror === 'function') this.options.onerror(failure);
          await this.release();
          if (!this.options.reconnect || failure.fatal) {
            this.setState('failed', failure.message);
            this.finish(failure);
            return;
          }
          if (performance.now() - begun > STABLE_MS) this.attempts = 0;
          const wait = backoffMs(this.attempts++);
          this.setState('retrying', failure.message + ' - next attempt in ' + Math.round(wait / 1000) + ' s');
          await new Promise(resolve => { this.skip = resolve; pause(wait, signal).then(resolve); });
          this.skip = null;
          if (!signal.aborted) this.setState('connecting');
        }
      }
    }

    /** Builds one peer connection, exchanges the offer and waits for the media path. */
    async connect() {
      const signal = this.abort.signal;
      const t0 = performance.now();
      const pc = new RTCPeerConnection({ iceServers: this.options.iceServers, bundlePolicy: 'max-bundle' });
      this.pc = pc;
      this.pending = [];
      this.canPatch = false;
      this.posted = false;
      let lose = null;
      this.lost = new Promise(resolve => { lose = resolve; });
      let timer = null;
      pc.addEventListener('connectionstatechange', () => {
        clearTimeout(timer);
        if (pc.connectionState === 'failed' || pc.connectionState === 'closed') lose();
        else if (pc.connectionState === 'disconnected') timer = setTimeout(lose, DISCONNECT_MS);
      });
      pc.addEventListener('icecandidate', event => {
        if (event.candidate && this.posted) this.late(event.candidate);
      });
      const senders = [];
      this.munge = {};
      for (const track of this.stream.getTracks()) {
        const transceiver = pc.addTransceiver(track, { direction: 'sendonly', streams: [this.stream] });
        const codec = (this.options[track.kind] || {}).codec || null;
        this.prefer(transceiver, track.kind, codec);
        senders.push([track.kind, transceiver.sender]);
      }
      if (!senders.length) throw new PublishError(0, 'There is nothing to send: choose a camera, a microphone or a screen.', '', true);
      this.senders = senders;
      await pc.setLocalDescription(this.reordered(await pc.createOffer()));
      await this.gathered(pc);
      if (signal.aborted) return;
      const offer = pc.localDescription.sdp;
      const t1 = performance.now();
      this.posted = true;
      const answer = await this.post(offer);
      const t2 = performance.now();
      // A server that takes no codec of a kind answers its section with port 0 and
      // goes on: the page says so rather than show "publishing" with nothing sent.
      const sent = senders.map(([kind]) => kind);
      this.rejected = rejectedKinds(answer).filter(kind => sent.includes(kind));
      if (this.rejected.length === new Set(sent).size) {
        throw new PublishError(406, 'The server took none of what this page sends.', hintFor(406, offer), true);
      }
      await pc.setRemoteDescription({ type: 'answer', sdp: answer });
      for (const [kind, sender] of senders) await this.limit(sender, (this.options[kind] || {}).maxBitrate);
      this.flush();
      await new Promise((resolve, reject) => {
        const up = () => pc.connectionState === 'connected';
        if (up()) { resolve(); return; }
        const check = () => {
          if (up()) done(resolve);
          else if (pc.connectionState === 'failed') done(() => reject(new PublishError(0, 'The media connection failed: no path to the server (a firewall, or UDP blocked).', '', false)));
        };
        const wait = setTimeout(() => done(() => reject(new PublishError(0, 'The media connection did not come up in ' + CONNECT_MS / 1000 + ' s.', '', false))), CONNECT_MS);
        const done = settle => { clearTimeout(wait); pc.removeEventListener('connectionstatechange', check); signal.removeEventListener('abort', gone); settle(); };
        const gone = () => done(resolve);
        pc.addEventListener('connectionstatechange', check);
        signal.addEventListener('abort', gone, { once: true });
      });
      const t3 = performance.now();
      /** Where the time of the last connection went: gathering, the exchange, the media path (ms). */
      this.timing = { gather: Math.round(t1 - t0), exchange: Math.round(t2 - t1), media: Math.round(t3 - t2), total: Math.round(t3 - t0) };
      if (!signal.aborted) this.setState('publishing', this.rejected.length ? 'the server took no ' + this.rejected.join(' or ') + ' (see the codec)' : '');
    }

    /** setCodecPreferences with the order (or the one codec) asked; refuses a codec the browser cannot send. */
    prefer(transceiver, kind, pinned) {
      const sender = window.RTCRtpSender;
      if (typeof transceiver.setCodecPreferences !== 'function' || !sender || typeof sender.getCapabilities !== 'function') {
        // No way to ask the transceiver: the offer's own m-line is put in order instead (see `reordered`).
        this.munge[kind] = pinned || true;
        return;
      }
      const all = (sender.getCapabilities(kind) || { codecs: [] }).codecs;
      const ordered = orderCodecs(all, kind, pinned);
      if (pinned && !ordered.some(codec => mimeOf(codec) === String(pinned).toLowerCase())) {
        throw new PublishError(0, 'This browser cannot send ' + pinned + '.', 'Choose a codec from the list, or Automatic.', true);
      }
      if (ordered.length) transceiver.setCodecPreferences(ordered);
    }

    /**
     * The offer, with the media sections of the kinds whose transceiver could
     * not be asked put in the order wanted (`reorderOffer`); a codec pinned
     * that the browser's own offer does not list is a refusal, as with
     * `setCodecPreferences`.
     */
    reordered(offer) {
      let sdp = offer.sdp;
      for (const [kind, want] of Object.entries(this.munge)) {
        const pinned = want === true ? null : want;
        if (pinned && !offeredCodecs(sdp)[kind].some(name => kind + '/' + name.toLowerCase() === String(pinned).toLowerCase())) {
          throw new PublishError(0, 'This browser cannot send ' + pinned + '.', 'Choose a codec from the list, or Automatic.', true);
        }
        sdp = reorderOffer(sdp, kind, pinned);
      }
      return { type: 'offer', sdp };
    }

    /**
     * Sends another source in the place of one the session has, with no new
     * offer (a camera switched for another, a screen shared in place of a
     * camera): the RTP stream goes on, the encoder starts a new picture.
     */
    async replaceTrack(track) {
      const found = this.senders.find(([kind]) => kind === track.kind);
      if (!found) throw new PublishError(0, 'This session sends no ' + track.kind + ': stop and start again to add one.', '', true);
      await found[1].replaceTrack(track);
    }

    /** Dials again now when the publisher is waiting out a pause (a page that came back to the front). */
    nudge() {
      if (this.skip) this.skip();
    }

    /** The cap on a sender's bit rate, by its parameters (not by rewriting the SDP). */
    async limit(sender, bitsPerSecond) {
      if (!bitsPerSecond) return;
      const parameters = sender.getParameters();
      if (!parameters.encodings || !parameters.encodings.length) parameters.encodings = [{}];
      for (const encoding of parameters.encodings) encoding.maxBitrate = bitsPerSecond;
      await sender.setParameters(parameters);
    }

    gathered(pc) {
      if (pc.iceGatheringState === 'complete') return Promise.resolve();
      return new Promise(resolve => {
        const done = () => { clearTimeout(timer); pc.removeEventListener('icegatheringstatechange', check); resolve(); };
        const check = () => { if (pc.iceGatheringState === 'complete') done(); };
        const timer = setTimeout(done, this.options.gatherMs);
        pc.addEventListener('icegatheringstatechange', check);
      });
    }

    /** POSTs the offer; returns the answer's SDP and notes the session's address. */
    async post(offer) {
      const signal = this.abort.signal;
      let response;
      try {
        response = await fetch(this.url, {
          method: 'POST', headers: this.headers({ 'Content-Type': 'application/sdp' }), body: offer,
          credentials: 'same-origin', cache: 'no-store', signal,
        });
      } catch (error) {
        if (signal.aborted) throw error;
        throw new PublishError(0, 'The server did not answer: ' + (error.message || error), 'Is the address right, and is the server running?', false);
      }
      const text = (await response.text()).slice(0, MAX_ANSWER).trim();
      if (!response.ok) {
        const retry = response.status >= 500 || response.status === 429 || response.status === 408;
        throw new PublishError(response.status, response.status + ' ' + (text || response.statusText), hintFor(response.status, offer), !retry);
      }
      if (!text.startsWith('v=')) throw new PublishError(response.status, 'The server answered with something that is not an SDP.', '', true);
      const where = response.headers.get('Location');
      if (where) {
        const resource = new URL(where, this.url);
        // A session address of another origin would make this page send its
        // DELETE (and its credential) there: not followed.
        this.resource = resource.origin === this.url.origin ? resource.href : null;
      }
      this.canPatch = /trickle-ice-sdpfrag/i.test(response.headers.get('Accept-Patch') || '') && !!this.resource;
      // A browser's parser wants every line ended, the last one too.
      return text + '\r\n';
    }

    /** A candidate found after the offer was read. */
    late(candidate) {
      this.pending.push(candidate);
      this.flush();
    }

    /** Sends the late candidates held, one PATCH at a time, when the server takes them. */
    flush() {
      if (!this.canPatch || !this.pending.length || !this.resource) return;
      const batch = this.pending.splice(0);
      const resource = this.resource;
      const pwd = icePwd(this.pc && this.pc.localDescription ? this.pc.localDescription.sdp : '');
      this.patching = this.patching.then(async () => {
        const groups = new Map();
        let ufrag = '';
        for (const candidate of batch) {
          ufrag = candidate.usernameFragment || ufrag;
          const mid = candidate.sdpMid || '0';
          groups.set(mid, (groups.get(mid) || []).concat(candidate.candidate));
        }
        try {
          await fetch(resource, {
            method: 'PATCH', headers: this.headers({ 'Content-Type': 'application/trickle-ice-sdpfrag', 'If-Match': '*' }),
            body: sdpFragment(ufrag, pwd, groups), credentials: 'same-origin', cache: 'no-store',
          });
        } catch (_) { /* a candidate lost: the others are in the offer */ }
      });
    }

    /** Ends the session on the server and closes the connection. */
    async release() {
      const resource = this.resource;
      this.resource = null;
      const pc = this.pc;
      this.pc = null;
      this.previousStats = null;
      if (pc) pc.close();
      if (resource) {
        try {
          await fetch(resource, { method: 'DELETE', headers: this.headers(), credentials: 'same-origin', cache: 'no-store', keepalive: true });
        } catch (_) { /* the server drops a session nobody sends to */ }
      }
    }

    /** Stops for good: the session is deleted on the server. */
    async stop() {
      if (this.state === 'stopped') return;
      this.abort.abort();
      this.finish(new PublishError(0, 'Stopped.', '', true));
      await this.release();
      this.setState('stopped');
    }

    /** `stop` for a page being closed: the DELETE leaves with `keepalive`, nothing is awaited. */
    stopNow() {
      this.abort.abort();
      this.finish(new PublishError(0, 'Stopped.', '', true));
      this.release();
      this.state = 'stopped';
    }

    /** The numbers a person reads, from `getStats()` (see `summarise`); null when not connected. */
    async stats() {
      if (!this.pc) return null;
      const now = performance.now();
      const out = summarise(await this.pc.getStats(), this.previousStats, now);
      this.previousStats = out;
      return out;
    }
  }

  Object.assign(window.OXWhip, { WhipPublisher, PublishError });
})();
