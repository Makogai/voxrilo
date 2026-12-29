{
  const $ = id => document.getElementById(id);

  // Point the main button at the download for this system.
  const agent = navigator.userAgent;
  const phone = /Android|iPhone|iPad|Mobile/.test(agent);
  const system = phone ? '' : /Windows/.test(agent) ? 'windows' : /Mac/.test(agent) ? 'macos' : /Linux|X11/.test(agent) ? 'linux' : '';
  const card = system && $(system);
  if (card) {
    const link = card.querySelector('a.button');
    const name = card.querySelector('h3').textContent;
    card.classList.add('here');
    $('get').href = link ? link.href : '#download';
    $('get').textContent = link ? `Download for ${name}` : `Coming soon for ${name}`;
  }

  // How often it was downloaded. Without an answer the badge stays hidden.
  fetch('https://api.github.com/repos/Makogai/voxrilo/releases?per_page=100')
    .then(reply => reply.ok ? reply.json() : [])
    .then(releases => {
      const total = releases.flatMap(r => r.assets).reduce((sum, a) => sum + a.download_count, 0);
      if (!total) return;
      const badge = $('count');
      badge.querySelector('b').textContent = total.toLocaleString('en');
      badge.querySelector('span').textContent = total === 1 ? 'download' : 'downloads';
      badge.hidden = false;
    })
    .catch(() => {});

  // The demonstration.
  const bars = $('bars'), pill = $('pill'), keys = $('keys'), words = $('words'), label = $('label');
  bars.innerHTML = '<i></i>'.repeat(9);
  const all = [...bars.children];
  const levels = Array(5).fill(.14);
  const draw = () => all.forEach((bar, i) => bar.style.transform = `scaleY(${levels[Math.abs(i - 4)]})`);
  [.7, .95, .6, .42, .2].forEach((v, i) => levels[i] = v);
  draw();
  if (!matchMedia('(prefers-reduced-motion: reduce)').matches) {
    const sentences = [
      'Can you move the review to Thursday? I need one more day for the numbers.',
      'Vidimo se sutra u devet, poneću dokumenta i kafu.',
      'Llego en diez minutos, empezad sin mí.',
      'Ich schicke dir den Entwurf heute Abend.',
    ];
    const wait = ms => new Promise(done => setTimeout(done, ms));
    const visible = () => document.hidden ? new Promise(done => document.addEventListener('visibilitychange', done, { once: true })) : null;
    const run = async () => {
      await wait(2600);
      for (let turn = 1; ; turn++) {
        await visible();
        pill.classList.add('off');
        words.textContent = '';
        await wait(700);
        keys.classList.add('down');
        await wait(130);
        levels.fill(.14);
        draw();
        pill.classList.remove('off', 'write');
        label.textContent = '0:00';
        await wait(120);
        keys.classList.remove('down');
        keys.classList.add('off');
        for (let i = 0; i < 34; i++) {
          const voice = i > 28 ? 0 : Math.max(0, Math.sin(i * .9) * .35 + Math.random() * .6);
          levels.pop();
          levels.unshift(.14 + .86 * Math.min(1, voice));
          draw();
          label.textContent = `0:0${Math.floor(i * .09)}`;
          await wait(90);
        }
        pill.classList.add('write');
        levels.fill(.14);
        draw();
        label.textContent = 'Writing';
        for (let i = 0; i < 4; i++) {
          all.forEach((bar, k) => bar.classList.toggle('on', k === i));
          await wait(80);
        }
        words.textContent = sentences[turn % sentences.length];
        pill.classList.add('off');
        keys.classList.remove('off');
        await wait(3200);
      }
    };
    run();
  }
}
