// Keep the variadic Xlib calls and XIM callback ABI on the C side.
#include <X11/Xlib.h>
#include <locale.h>
#include <stdlib.h>
#include <string.h>
#include <wchar.h>

// Xlib reads the process LC_CTYPE, even when uselocale selects UTF-8.
// Never change it after another thread starts or override an app locale.
void rwg_im_init_locale(void) {
#ifdef __GLIBC__
    extern char __libc_single_threaded __attribute__((weak));
    if (&__libc_single_threaded && __libc_single_threaded) {
        const char *current = setlocale(LC_CTYPE, NULL);
        if (current && !strcmp(current, "C"))
            setlocale(LC_CTYPE, "");
    }
#endif
}

typedef void (*Edit)(void *, int, int, int, int, const char *, size_t, const XIMFeedback *, size_t);
typedef struct {
    XIM im;
    XIC ic;
    Edit edit;
    void *state;
    XIMStyle style;
    XIMCallback callbacks[4];
} Input;

static int start(XIC ic, Input *in, XPointer data) {
    in->edit(in->state, 0, 0, 0, 0, NULL, 0, NULL, 0);
    return -1;
}
static void done(XIC ic, Input *in, XPointer data) { in->edit(in->state, 2, 0, 0, 0, NULL, 0, NULL, 0); }
static void draw(XIC ic, Input *in, XIMPreeditDrawCallbackStruct *d) {
    if (!d)
        return;
    XIMText *t = d->text;
    const char *text = NULL;
    char *converted = NULL;
    size_t n = 0;
    if (t && t->length && t->encoding_is_wchar && t->string.wide_char) {
        converted = calloc(t->length, MB_CUR_MAX);
        if (!converted)
            return;
        mbstate_t state = {0};
        for (size_t i = 0; i < t->length; ++i) {
            size_t k = wcrtomb(converted + n, t->string.wide_char[i], &state);
            if (k == (size_t)-1)
                break;
            n += k;
        }
        text = converted;
    } else if (t && !t->encoding_is_wchar && t->string.multi_byte) {
        text = t->string.multi_byte;
        n = strlen(text);
    }
    // A draw can change only the highlighted clause, without replacing text.
    int kind = !text && t && t->feedback ? 4 : 1;
    in->edit(in->state, kind, d->chg_first, d->chg_length, d->caret, text, n,
             t ? t->feedback : NULL, t ? t->length : 0);
    free(converted);
}
static void caret(XIC ic, Input *in, XIMPreeditCaretCallbackStruct *c) {
    if (c && c->direction == XIMAbsolutePosition)
        in->edit(in->state, 3, 0, 0, c->position, NULL, 0, NULL, 0);
}
#define RWG_LIBRARY "libX11.so.6"
#define RWG_SYMBOLS(F) F(XCloseIM) \
    F(XCreateIC) \
    F(XDestroyIC) \
    F(XFree) \
    F(XGetICValues) \
    F(XGetIMValues) \
    F(XGetWindowAttributes) \
    F(XOpenIM) \
    F(XSelectInput) \
    F(XSetICFocus) \
    F(XSetICValues) \
    F(XSetLocaleModifiers) \
    F(XUnsetICFocus) \
    F(XVaCreateNestedList) \
    F(Xutf8LookupString) \
    F(Xutf8ResetIC)
#include "optional.h"

Input *rwg_im_new(Display *d, Window w, Edit edit, void *state) {
    if (!available())
        return NULL;
    Input *in = calloc(1, sizeof(Input));
    if (!in)
        return NULL;
    in->edit = edit;
    in->state = state;
    api.XSetLocaleModifiers("");
    in->im = api.XOpenIM(d, NULL, NULL, NULL);
    if (!in->im) {
        api.XSetLocaleModifiers("@im=none");
        in->im = api.XOpenIM(d, NULL, NULL, NULL);
        api.XSetLocaleModifiers("");
    }
    if (!in->im) {
        free(in);
        return NULL;
    }
    XIMStyles *styles = NULL;
    api.XGetIMValues(in->im, XNQueryInputStyle, &styles, NULL);
    XIMStyle pref[] = {XIMPreeditCallbacks | XIMStatusNothing, XIMPreeditCallbacks | XIMStatusNone,
                       XIMPreeditPosition | XIMStatusNothing, XIMPreeditNothing | XIMStatusNothing,
                       XIMPreeditNone | XIMStatusNone};
    for (size_t i = 0; styles && !in->ic && i < sizeof(pref) / sizeof(*pref); ++i) {
        int found = 0;
        for (int j = 0; j < styles->count_styles; ++j)
            found |= styles->supported_styles[j] == pref[i];
        if (!found)
            continue;
        in->style = pref[i];
        XVaNestedList attrs = NULL;
        XPoint spot = {0, 0};
        if (in->style & XIMPreeditCallbacks) {
            XIMProc procs[] = {(XIMProc)(void (*)(void))start, (XIMProc)draw, (XIMProc)done,
                               (XIMProc)caret};
            for (int j = 0; j < 4; ++j)
                in->callbacks[j] = (XIMCallback){(XPointer)in, procs[j]};
            attrs = api.XVaCreateNestedList(0, XNPreeditStartCallback, &in->callbacks[0],
                                        XNPreeditDrawCallback, &in->callbacks[1],
                                        XNPreeditDoneCallback, &in->callbacks[2],
                                        XNPreeditCaretCallback, &in->callbacks[3], NULL);
        } else if (in->style & XIMPreeditPosition) {
            attrs = api.XVaCreateNestedList(0, XNSpotLocation, &spot, NULL);
        }
        in->ic = api.XCreateIC(in->im, XNInputStyle, in->style, XNClientWindow, w, XNFocusWindow, w,
                           attrs ? XNPreeditAttributes : NULL, attrs, NULL);
        if (attrs)
            api.XFree(attrs);
    }
    if (styles)
        api.XFree(styles);
    if (!in->ic) {
        api.XCloseIM(in->im);
        free(in);
        return NULL;
    }
    long mask = 0;
    XWindowAttributes attr;
    if (!api.XGetICValues(in->ic, XNFilterEvents, &mask, NULL) && api.XGetWindowAttributes(d, w, &attr))
        api.XSelectInput(d, w, attr.your_event_mask | mask);
    api.XUnsetICFocus(in->ic);
    return in;
}
void rwg_im_drop(Input *in) {
    api.XDestroyIC(in->ic);
    api.XCloseIM(in->im);
    free(in);
}
void rwg_im_focus(Input *in, int on) {
    if (on)
        api.XSetICFocus(in->ic);
    else {
        api.XUnsetICFocus(in->ic);
        char *discard = api.Xutf8ResetIC(in->ic);
        if (discard)
            api.XFree(discard);
    }
}
void rwg_im_position(Input *in, short x, short y) {
    if (!(in->style & (XIMPreeditPosition | XIMPreeditCallbacks)))
        return;
    XPoint spot = {x, y};
    XVaNestedList attrs = api.XVaCreateNestedList(0, XNSpotLocation, &spot, NULL);
    if (attrs) {
        api.XSetICValues(in->ic, XNPreeditAttributes, attrs, NULL);
        api.XFree(attrs);
    }
}
int rwg_im_lookup(Input *in, XKeyPressedEvent *event, char *text, int capacity) {
    Status status;
    KeySym sym;
    int n = api.Xutf8LookupString(in->ic, event, text, capacity, &sym, &status);
    if (status == XBufferOverflow)
        return -n;
    return (status == XLookupChars || status == XLookupBoth) ? n : 0;
}
