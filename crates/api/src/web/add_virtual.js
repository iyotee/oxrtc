// The add page's test-pattern builder (F16 FFAPI3): a picture FFmpeg makes up
// (`ffmpeg:virtual?...`), for trying a player, a recording or a transcode with
// no camera. It only writes the text of a source, in go2rtc's words, which the
// form submits through PUT /api/streams like any other.
'use strict';

(function () {
  const { el } = OX;

  const PATTERNS = [
    ['testsrc', 'Test pattern with a clock'],
    ['smptebars', 'Colour bars'],
    ['color', 'One colour'],
  ];
  const SIZES = ['640x360', '1280x720', '1920x1080', '2560x1440', '3840x2160'];
  const CODECS = [['h264', 'H.264'], ['h265', 'H.265'], ['mjpeg', 'Motion JPEG']];
  // FFmpeg's colour names and 0xRRGGBB, with an alpha after an @; never a `#`,
  // `&` or space, which would end or split the source text.
  const COLOUR = /^[A-Za-z0-9_.@]{1,32}$/;
  const TIMESTAMP = 'x=10:y=10:fontsize=24:fontcolor=white';

  /** The source text for the choices, or the reason the choices cannot make one. */
  OX.virtualSource = function (choice) {
    const rate = Number(choice.rate);
    if (!Number.isInteger(rate) || rate < 1 || rate > 120) return { error: 'The rate is a whole number of pictures a second, 1 to 120.' };
    if (!SIZES.includes(choice.size)) return { error: 'Choose a size of the list.' };
    if (!PATTERNS.some(p => p[0] === choice.pattern)) return { error: 'Choose a pattern of the list.' };
    if (!CODECS.some(c => c[0] === choice.codec)) return { error: 'Choose a codec of the list.' };
    let text = 'ffmpeg:virtual?video=' + choice.pattern;
    if (choice.pattern === 'color') {
      if (!COLOUR.test(choice.colour || '')) return { error: 'A colour is a name such as red, or 0xRRGGBB.' };
      text += '&color=' + choice.colour;
    }
    text += '&size=' + choice.size + '&rate=' + rate + '#video=' + choice.codec;
    if (choice.timestamp) text += '#drawtext=' + TIMESTAMP;
    return { text };
  };

  function field(label, control, id, hint) {
    return el('div', { class: 'field' }, el('label', { for: id }, label), control, hint ? el('span', { class: 'hint' }, hint) : null);
  }

  function select(id, options, chosen) {
    return el('select', { id }, options.map(o => {
      const [value, text] = Array.isArray(o) ? o : [o, o];
      return el('option', { value, text, selected: value === chosen });
    }));
  }

  /** The builder: `use(sourceText)` puts the text into the form. */
  OX.addVirtual = function (use) {
    const pattern = select('virtual-pattern', PATTERNS, 'testsrc');
    const colour = el('input', { id: 'virtual-colour', type: 'text', value: 'blue', maxlength: '32', spellcheck: 'false', autocomplete: 'off' });
    const colourField = field('Colour', colour, 'virtual-colour', 'A name such as red or green, or 0xRRGGBB.');
    colourField.hidden = true;
    const size = select('virtual-size', SIZES, '1280x720');
    const rate = el('input', { id: 'virtual-rate', type: 'number', min: '1', max: '120', value: '25', inputmode: 'numeric' });
    const codec = select('virtual-codec', CODECS, 'h264');
    const stamp = el('input', { id: 'virtual-stamp', type: 'checkbox' });
    const result = el('div', { role: 'status', 'aria-live': 'polite' });
    pattern.addEventListener('change', () => { colourField.hidden = pattern.value !== 'color'; });
    // Enter in a field builds the pattern: it must not submit the stream's form.
    [colour, rate].forEach(input => input.addEventListener('keydown', ev => {
      if (ev.key === 'Enter') { ev.preventDefault(); make(); }
    }));
    function make() {
      const built = OX.virtualSource({
        pattern: pattern.value, colour: colour.value.trim(), size: size.value, rate: rate.value.trim(),
        codec: codec.value, timestamp: stamp.checked,
      });
      if (built.error) {
        OX.fill(result, el('p', { class: 'notice bad' }, built.error));
        return;
      }
      OX.fill(result, el('p', { class: 'hint' }, 'Source filled in: ', el('code', { text: built.text })));
      use(built.text);
    }
    const clock = el('div', { class: 'field' }, el('label', {}, stamp, ' Draw the time on the picture'));
    // Hidden until the server says it reads a test pattern (and a clock).
    const builder = el('details', { class: 'virtual', hidden: true },
      el('summary', {}, 'Test pattern'),
      el('p', { class: 'hint' }, 'A picture FFmpeg makes up, encoded here: for trying a player, a recording or a transcode with no camera.'),
      el('div', { class: 'stack' },
        field('Pattern', pattern, 'virtual-pattern'),
        colourField,
        field('Size', size, 'virtual-size'),
        field('Pictures a second', rate, 'virtual-rate'),
        field('Video', codec, 'virtual-codec', 'FFmpeg encodes the picture: it costs a processor.'),
        clock,
        el('div', { class: 'toolbar' }, el('button', { type: 'button', onclick: make }, 'Use this test pattern'))),
      result);
    OX.ffmpegFacts().then(info => {
      const inputs = (info && info.inputs) || {};
      builder.hidden = !inputs.virtual;
      clock.hidden = !inputs.drawtext;
    });
    return builder;
  };
})();
