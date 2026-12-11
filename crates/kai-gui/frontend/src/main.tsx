import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import { App } from './App';
import { AppProvider } from './lib/store';
import './app.css';

const rootEl = document.getElementById('root');
if (!rootEl) throw new Error('elemento #root não encontrado');

createRoot(rootEl).render(
  <StrictMode>
    <AppProvider>
      <App />
    </AppProvider>
  </StrictMode>,
);
