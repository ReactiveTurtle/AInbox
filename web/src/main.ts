import { bootstrapApplication } from '@angular/platform-browser';
import { appConfig } from './app/app.config';
import { App } from './app/app';
import { ConsumerAccess } from './app/consumer-access';

const root =
  new URLSearchParams(window.location.search).get('view') === 'consumers' ? ConsumerAccess : App;
bootstrapApplication(root, appConfig).catch(() => console.error('AInbox UI initialization failed'));
