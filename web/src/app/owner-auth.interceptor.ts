import { inject } from '@angular/core';
import { HttpErrorResponse, HttpInterceptorFn } from '@angular/common/http';
import { catchError, map, throwError } from 'rxjs';
import { OwnerSession } from './owner-session';
import { ownerAdminUrl } from './owner-session-policy';

export const ownerAuthInterceptor: HttpInterceptorFn = (request, next) => {
  const url = ownerAdminUrl(request.url, window.location.origin);
  if (!url) return next(request);
  const session = inject(OwnerSession);
  const token = session.currentToken();
  const version = session.generation();
  const authWrite =
    request.method === 'POST' &&
    ['/admin/auth/register', '/admin/auth/login', '/admin/auth/logout'].includes(url.pathname);
  let headers = request.headers;
  if (token && !headers.has('Authorization'))
    headers = headers.set('Authorization', `Bearer ${token}`);
  if (authWrite && !headers.has('X-AInbox-Admin')) headers = headers.set('X-AInbox-Admin', '1');
  // Logout intentionally clears local state before its response. Its caller fences
  // the status message; it never returns private data or invalidates a newer login.
  const logout = request.method === 'POST' && url.pathname === '/admin/auth/logout';
  const publicAuth = ['/admin/auth/login', '/admin/auth/register', '/admin/auth/status'].includes(
    url.pathname,
  );
  return next(request.clone({ headers })).pipe(
    map((event) => {
      if (!logout && version !== session.generation())
        throw new HttpErrorResponse({ status: 0, statusText: 'Owner session changed' });
      return event;
    }),
    catchError((error: unknown) => {
      if (
        version === session.generation() &&
        token &&
        !publicAuth &&
        error instanceof HttpErrorResponse &&
        error.status === 401
      )
        session.clear();
      return throwError(() => error);
    }),
  );
};
