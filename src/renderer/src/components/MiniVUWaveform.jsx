import { useRef, useEffect } from 'react';
import './MiniVUWaveform.css';

const MiniVUWaveform = ({ analyser = null, active = false, height = 12 }) => {
  const canvasRef = useRef(null);
  const rafRef = useRef(null);
  const bufRef = useRef(null);

  useEffect(() => {
    if (!analyser || !canvasRef.current) return;

    const canvas = canvasRef.current;
    const ctx = canvas.getContext('2d');
    const dpr = window.devicePixelRatio || 1;

    let logicalW = 0;
    let logicalH = 0;
    let cachedAccent = '#1db954';
    let cachedGrad = null;

    const readAccent = () => {
      try {
        const val = getComputedStyle(document.documentElement).getPropertyValue('--accent-color').trim();
        cachedAccent = val || '#1db954';
      } catch (e) {
        cachedAccent = '#1db954';
      }
      if (logicalH > 0) {
        cachedGrad = ctx.createLinearGradient(0, 0, 0, logicalH);
        cachedGrad.addColorStop(0, cachedAccent);
        cachedGrad.addColorStop(1, 'rgba(255,255,255,0.03)');
      }
    };

    const resize = () => {
      const rect = canvas.getBoundingClientRect();
      logicalW = Math.max(2, rect.width);
      logicalH = Math.max(2, rect.height);
      canvas.width = Math.max(2, Math.floor(logicalW * dpr));
      canvas.height = Math.max(2, Math.floor(logicalH * dpr));
      try { ctx.setTransform(dpr, 0, 0, dpr, 0, 0); } catch (e) {}
      readAccent();
    };

    resize();

    // If paused/inactive, clear the canvas and do not run the 60fps loop
    if (!active) {
      ctx.clearRect(0, 0, logicalW, logicalH);
      return;
    }

    const onResize = () => resize();
    window.addEventListener('resize', onResize);

    // Observe accent color changes on <html> style without polling getComputedStyle every frame
    let styleObserver = null;
    if (typeof MutationObserver !== 'undefined') {
      styleObserver = new MutationObserver(() => readAccent());
      styleObserver.observe(document.documentElement, { attributes: true, attributeFilter: ['style', 'class'] });
    }

    // Use time-domain data for smooth waveform visualization
    const bufLen = analyser.fftSize || 1024;
    if (!bufRef.current || bufRef.current.length !== bufLen) bufRef.current = new Uint8Array(bufLen);

    const cssGet = (name, fallback) => {
      try { const val = getComputedStyle(document.documentElement).getPropertyValue(name); return val ? parseFloat(val) : fallback; } catch (e) { return fallback; }
    };
    const amplitude = cssGet('--vu-amplitude', 0.95);
    const lineWidth = cssGet('--vu-line-width', 2);

    // Preallocated point coordinate buffers to avoid per-frame object allocations
    const pointsX = new Float32Array(bufLen);
    const pointsY = new Float32Array(bufLen);

    let running = !document.hidden;

    const draw = () => {
      if (!running) {
        rafRef.current = null;
        return;
      }
      try {
        const buf = bufRef.current;
        analyser.getByteTimeDomainData(buf);
        const w = logicalW;
        const h = logicalH;

        let sum = 0;
        for (let i = 0; i < buf.length; i++) {
          const v = (buf[i] - 128) / 128;
          sum += v * v;
        }
        const rms = Math.sqrt(sum / buf.length);

        ctx.clearRect(0, 0, w, h);
        ctx.fillStyle = 'rgba(255,255,255,0.02)';
        ctx.fillRect(0, 0, w, h);

        const sampleCount = Math.min(buf.length, Math.max(64, Math.floor(w / 2)));
        const step = Math.max(1, Math.floor(buf.length / sampleCount));
        const xStep = Math.ceil(w / sampleCount);
        const midY = h / 2;
        let count = 0;
        for (let i = 0, x = 0; i < buf.length && x < w; i += step, x += xStep) {
          const v = (buf[i] - 128) / 128;
          pointsX[count] = x < w ? x : w;
          pointsY[count] = midY - v * midY * amplitude;
          count++;
        }

        if (count > 1) {
          ctx.lineJoin = 'round';
          ctx.lineCap = 'round';
          ctx.lineWidth = Math.max(1, lineWidth);

          // Primary stroke (no heavy shadowBlur on 2D canvas)
          ctx.beginPath();
          ctx.moveTo(pointsX[0], pointsY[0]);
          for (let i = 1; i < count; i++) {
            const px = pointsX[i - 1];
            const py = pointsY[i - 1];
            const cx = (px + pointsX[i]) * 0.5;
            const cy = (py + pointsY[i]) * 0.5;
            ctx.quadraticCurveTo(px, py, cx, cy);
          }
          ctx.strokeStyle = cachedAccent;
          ctx.stroke();

          // Fill under curve using cached gradient
          ctx.lineTo(w, h);
          ctx.lineTo(0, h);
          ctx.closePath();
          ctx.fillStyle = cachedGrad || cachedAccent;
          ctx.globalAlpha = Math.min(1, 0.7 + rms * 0.6);
          ctx.fill();
          ctx.globalAlpha = 1;

          // Subtle pulsing top bar to emphasize beats
          if (rms > 0.02) {
            ctx.fillStyle = `rgba(255,255,255,${Math.min(0.18, rms * 0.5)})`;
            ctx.fillRect(0, 0, Math.min(w, Math.round(w * (rms * 3))), 2);
          }
        }
      } catch (e) {
        // ignore drawing errors
      }
      rafRef.current = requestAnimationFrame(draw);
    };

    const onVisibilityChange = () => {
      if (document.hidden) {
        running = false;
        if (rafRef.current) {
          cancelAnimationFrame(rafRef.current);
          rafRef.current = null;
        }
      } else if (!running) {
        running = true;
        rafRef.current = requestAnimationFrame(draw);
      }
    };
    document.addEventListener('visibilitychange', onVisibilityChange);

    if (running) {
      rafRef.current = requestAnimationFrame(draw);
    }

    return () => {
      running = false;
      window.removeEventListener('resize', onResize);
      document.removeEventListener('visibilitychange', onVisibilityChange);
      if (styleObserver) styleObserver.disconnect();
      try { if (rafRef.current) cancelAnimationFrame(rafRef.current); } catch (e) {}
      rafRef.current = null;
    };
  }, [analyser, active]);

  return (
    <div className={`mini-vu-wave ${active ? 'active' : 'inactive'}`}>
      <canvas ref={canvasRef} style={{ width: '100%', height: `${height}px`, display: 'block' }} />
    </div>
  );
};

export default MiniVUWaveform;
