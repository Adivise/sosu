import React from 'react';
import ReactDOM from 'react-dom/client';
import { installTauriBridge } from './src/tauriBridge';
import MiniPlayer from './src/components/MiniPlayer';

installTauriBridge();

ReactDOM.createRoot(document.getElementById('root')).render(
  <React.StrictMode>
    <MiniPlayer />
  </React.StrictMode>
);
