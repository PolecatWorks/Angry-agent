import { HttpInterceptorFn, HttpErrorResponse } from '@angular/common/http';
import { inject } from '@angular/core';
import { Router } from '@angular/router';
import { catchError, throwError } from 'rxjs';
import { SharedContextService } from '@polecatworks/mfe-shared';

function isApiRequestUrl(url: string): boolean {
  if (!url) {
    return false;
  }
  if (url.startsWith('/api/')) {
    return true;
  }
  if (typeof window !== 'undefined' && window.location?.origin) {
    try {
      const parsed = new URL(url);
      return parsed.origin === window.location.origin && parsed.pathname.startsWith('/api/');
    } catch {
      return false;
    }
  }
  return false;
}

export const devAuthInterceptor: HttpInterceptorFn = (req, next) => {
  const router = inject(Router);
  const sharedContext = inject(SharedContextService);

  const token = sharedContext.getAccessToken();

  let authReq = req;
  if (token && !req.headers.has('Authorization') && isApiRequestUrl(req.url)) {
    authReq = req.clone({
      setHeaders: {
        Authorization: `Bearer ${token}`,
      },
    });
  }

  return next(authReq).pipe(
    catchError((error: HttpErrorResponse) => {
      if (error.status === 401 || error.status === 403) {
        const errorMsg =
          error.error?.error || 'Authentication failed. Please check your credentials or access rights.';
        router.navigate(['error'], { state: { error: errorMsg } });
      }
      return throwError(() => error);
    })
  );
};
