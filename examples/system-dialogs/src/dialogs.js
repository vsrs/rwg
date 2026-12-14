function showResult(value) { document.querySelector('#result').textContent = String(value); }
function select(mode) {
  if (mode.startsWith('rust')) { host.select(mode); return; }
  const folder = mode.includes('folder');
  const options = {
    caption: folder ? 'rwg JS folder dialog' : 'rwg JS file dialog',
    multiple: mode.includes('multiple')
  };
  if (!folder) Object.assign(options, {
    filter: 'Text|*.txt;*.md|All files|*.*',
    extension: 'txt'
  });
  const save = mode.includes('save');
  if (save) options.name = 'untitled.txt';
  function done(value) { showResult(JSON.stringify(value)); host.result(JSON.stringify(value)); }
  function fail(error) { showResult(String(error)); host.result(String(error)); }
  try {
    if (mode.includes('async')) {
      (folder ? window.openFolderAsync(options) : save ? window.saveFileAsync(options) : window.openFileAsync(options)).then(done, fail);
    } else { done(folder ? window.openFolder(options) : save ? window.saveFile(options) : window.openFile(options)); }
  } catch (error) { fail(error); }
}
document.on('DOMContentLoaded', () => {
  for (const button of document.querySelectorAll('button')) {
    button.on('click', () => select(button.getAttribute('data-mode')));
  }
  const scenario = host.scenario();
  if (scenario) {
    setInterval(() => console.log('DIALOG tick'), 100);
    setTimeout(() => select(scenario), 100);
  }
});
