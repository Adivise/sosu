import { Disc3, FolderSearch, Library, Sparkles } from 'lucide-react';
import './LoadingScreen.css';
import { VERSION } from '../version';

const LoadingScreen = ({ loadingProgress = { current: 0, total: 0 } }) => {
  const total = Number(loadingProgress.total) || 0;
  const current = Number(loadingProgress.current) || 0;
  const hasProgress = total > 0;
  const percentage = typeof loadingProgress.percent === 'number'
    ? Math.min(100, Math.max(0, Math.round(loadingProgress.percent)))
    : (hasProgress ? Math.min(100, Math.round((current / total) * 100)) : 0);

  const isLazer = loadingProgress.stage === 'osu!lazer';
  const stageLabel = isLazer
    ? 'Scanning osu!lazer beatmaps'
    : hasProgress
      ? 'Indexing your osu! music library'
      : 'Preparing your music library';

  const activeStep = !hasProgress ? 0 : percentage < 100 ? 1 : 2;
  const steps = [
    { label: 'Detect', icon: FolderSearch },
    { label: 'Scan Songs', icon: Library },
    { label: 'Ready', icon: Sparkles },
  ];

  return (
    <div className="loading-screen">
      <div className="loading-background-gradient"></div>
      <div className="loading-ambient-orb loading-ambient-orb-1"></div>
      <div className="loading-ambient-orb loading-ambient-orb-2"></div>

      <div className="loading-card">
        <div className="loading-header">
          <div className="loading-icon-wrapper">
            <div className="loading-ring-spin"></div>
            <div className="loading-icon-core">
              <Disc3 size={42} className="loading-icon" />
            </div>
            <div className="loading-pulse-ring"></div>
            <div className="loading-pulse-ring delay-1"></div>
          </div>

          <div className="loading-brand">
            <h1 className="loading-title">
              <span className="loading-title-main">sosu!</span>
              <span className="loading-version">v{VERSION}</span>
            </h1>
            <p className="loading-subtitle">osu! Music Player</p>
          </div>
        </div>

        <div className="loading-steps" aria-label="Setup progress">
          {steps.map((step, index) => {
            const StepIcon = step.icon;
            const stateClass =
              index < activeStep ? 'done' : index === activeStep ? 'active' : 'upcoming';
            return (
              <div key={step.label} className={`loading-step ${stateClass}`}>
                <span className="loading-step-icon">
                  <StepIcon size={14} />
                </span>
                <span className="loading-step-label">{step.label}</span>
              </div>
            );
          })}
        </div>

        <div className="loading-status-panel">
          <div className="loading-status-top">
            <div className="loading-status-text-group">
              <span className="loading-status-dot"></span>
              <p className="loading-text">{stageLabel}</p>
            </div>
            <span className="loading-stage-pill">
              {isLazer ? 'osu!lazer' : hasProgress ? `${percentage}%` : 'Initializing'}
            </span>
          </div>

          <div className="loading-progress-bar-container">
            <div className="loading-progress-bar">
              {hasProgress ? (
                <div
                  className="loading-progress-fill"
                  style={{ width: `${percentage}%` }}
                ></div>
              ) : (
                <div className="loading-progress-indeterminate"></div>
              )}
            </div>
          </div>

          <div className="loading-progress-info">
            <span className="loading-count">
              {hasProgress
                ? `${current.toLocaleString()} / ${total.toLocaleString()} ${loadingProgress.unit || 'songs'}`
                : 'Looking for beatmap folders and cached tracks...'}
            </span>
            {hasProgress && isLazer && (
              <span className="loading-percentage">{percentage}%</span>
            )}
          </div>
        </div>

        <p className="loading-tip">
          First-time scan indexes your beatmaps &amp; audio metadata. Future launches will open instantly from cache.
        </p>
      </div>
    </div>
  );
};

export default LoadingScreen;
