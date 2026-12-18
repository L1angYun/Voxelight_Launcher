import React, { Suspense, lazy } from 'react';
import ReactDOM from 'react-dom/client';
import './design/fonts.css';
import './design/tokens.css';
import './design/global.css';
import './design/surfaces.css';
import './design/roles.css';
import './design/controls.css';
import './design/states.css';
import './design/arrive.css';
import './design/overlays.css';
import './design/panel-material.css';
import { App } from './app/App';
import { installContextMenuGuard } from './lib/nativeContextMenu';

installContextMenuGuard(document);

const PrimitiveGallery = import.meta.env.DEV
  ? lazy(() => import('./test/PrimitiveGallery'))
  : null;

const isDevGallery = Boolean(
  import.meta.env.DEV
  && PrimitiveGallery
  && window.location.pathname === '/__dev/primitives',
);

ReactDOM.createRoot(document.getElementById('root')!).render(
  <React.StrictMode>
    {isDevGallery && PrimitiveGallery ? (
      <Suspense fallback={null}>
        <PrimitiveGallery />
      </Suspense>
    ) : (
      <App />
    )}
  </React.StrictMode>,
);
