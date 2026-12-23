import { bootstrapApplication } from '@angular/platform-browser';
import { appConfig } from './app/app.config';
import { App } from './app/app';
// LocalAdmin is bound to the literal loopback origin. Use the same host before
// checking its cookie or rendering a helper command; localhost is not that origin.
const address = new URL(window.location.href);
if (address.protocol === 'http:' && address.hostname === 'localhost' && address.port) {
  address.hostname = '127.0.0.1';
  window.location.replace(address.href);
} else {
  bootstrapApplication(App, appConfig).catch(() =>
    console.error('AInbox UI initialization failed'),
  );
}
