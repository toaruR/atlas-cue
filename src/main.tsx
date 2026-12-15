import { createRoot } from 'react-dom/client';
import { App } from './App';
import './styles.css';

// Keep WebView2's editing menu available for text entry and copying paths.
document.addEventListener('contextmenu', event => {
  const target = event.target;
  if (target instanceof HTMLElement && target.isContentEditable) return;
  if (target instanceof HTMLTextAreaElement && target.matches(':enabled')) return;
  if (target instanceof HTMLInputElement && target.matches(':enabled') &&
    ['text', 'search', 'number'].includes(target.type)) return;
  event.preventDefault();
});

createRoot(document.getElementById('root')!).render(<App />);
