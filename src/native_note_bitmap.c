/* The RichEdit control owns a static, inert bitmap, never a clipboard OLE
 * package or link. The original PNG and Markdown anchor remain in SQLite. */
#define COBJMACROS
#include <windows.h>
#include <ole2.h>
#include <richedit.h>
#include <richole.h>
#include <string.h>

typedef struct {
    IDataObject iface;
    LONG references;
    DWORD width, height;
    BYTE pixels[1];
} BitmapData;

static HRESULT STDMETHODCALLTYPE bitmap_query(IDataObject *self, REFIID iid, void **out) {
    *out = NULL;
    if (!IsEqualIID(iid, &IID_IUnknown) && !IsEqualIID(iid, &IID_IDataObject)) return E_NOINTERFACE;
    *out = self;
    IDataObject_AddRef(self);
    return S_OK;
}
static ULONG STDMETHODCALLTYPE bitmap_add(IDataObject *self) {
    return InterlockedIncrement(&((BitmapData *)self)->references);
}
static ULONG STDMETHODCALLTYPE bitmap_release(IDataObject *self) {
    LONG refs = InterlockedDecrement(&((BitmapData *)self)->references);
    if (!refs) HeapFree(GetProcessHeap(), 0, self);
    return refs;
}
static HRESULT STDMETHODCALLTYPE bitmap_can_get(IDataObject *self, FORMATETC *fmt) {
    (void)self;
    if (fmt->cfFormat != CF_DIB) return DV_E_FORMATETC;
    if (!(fmt->tymed & TYMED_HGLOBAL)) return DV_E_TYMED;
    if (fmt->dwAspect != DVASPECT_CONTENT) return DV_E_DVASPECT;
    if (fmt->lindex != -1) return DV_E_LINDEX;
    return S_OK;
}
static HRESULT STDMETHODCALLTYPE bitmap_get(IDataObject *self, FORMATETC *fmt, STGMEDIUM *result) {
    BitmapData *data = (BitmapData *)self;
    HRESULT hr = bitmap_can_get(self, fmt);
    BITMAPINFOHEADER info = {0};
    BYTE *buffer;
    DWORD size = data->width * data->height * 4;
    HGLOBAL handle;
    memset(result, 0, sizeof(*result));
    if (FAILED(hr)) return hr;
    handle = GlobalAlloc(GMEM_MOVEABLE, sizeof(info) + size);
    if (!handle) return E_OUTOFMEMORY;
    buffer = GlobalLock(handle);
    if (!buffer) { GlobalFree(handle); return E_OUTOFMEMORY; }
    info.biSize = sizeof(info);
    info.biWidth = data->width;
    info.biHeight = data->height;
    info.biPlanes = 1;
    info.biBitCount = 32;
    info.biCompression = BI_RGB;
    info.biSizeImage = size;
    memcpy(buffer, &info, sizeof(info));
    memcpy(buffer + sizeof(info), data->pixels, size);
    GlobalUnlock(handle);
    result->tymed = TYMED_HGLOBAL;
    result->hGlobal = handle;
    return S_OK;
}
static HRESULT STDMETHODCALLTYPE bitmap_get_here(IDataObject *s, FORMATETC *f, STGMEDIUM *m) { (void)s;(void)f;(void)m; return E_NOTIMPL; }
static HRESULT STDMETHODCALLTYPE bitmap_canonical(IDataObject *s, FORMATETC *f, FORMATETC *o) { (void)s;(void)f; o->ptd = NULL; return E_NOTIMPL; }
static HRESULT STDMETHODCALLTYPE bitmap_set(IDataObject *s, FORMATETC *f, STGMEDIUM *m, BOOL b) { (void)s;(void)f;(void)m;(void)b; return E_NOTIMPL; }
static HRESULT STDMETHODCALLTYPE bitmap_enum(IDataObject *s, DWORD d, IEnumFORMATETC **e) { (void)s;(void)d; *e = NULL; return E_NOTIMPL; }
static HRESULT STDMETHODCALLTYPE bitmap_advise(IDataObject *s, FORMATETC *f, DWORD d, IAdviseSink *a, DWORD *o) { (void)s;(void)f;(void)d;(void)a; *o = 0; return OLE_E_ADVISENOTSUPPORTED; }
static HRESULT STDMETHODCALLTYPE bitmap_unadvise(IDataObject *s, DWORD d) { (void)s;(void)d; return OLE_E_ADVISENOTSUPPORTED; }
static HRESULT STDMETHODCALLTYPE bitmap_enum_advise(IDataObject *s, IEnumSTATDATA **e) { (void)s; *e = NULL; return OLE_E_ADVISENOTSUPPORTED; }
static IDataObjectVtbl bitmap_vtable = {
    bitmap_query, bitmap_add, bitmap_release, bitmap_get, bitmap_get_here, bitmap_can_get,
    bitmap_canonical, bitmap_set, bitmap_enum, bitmap_advise, bitmap_unadvise, bitmap_enum_advise,
};

static LPRICHEDITOLE editor_ole(HWND window) {
    LPRICHEDITOLE result = NULL;
    SendMessageW(window, EM_GETOLEINTERFACE, 0, (LPARAM)&result);
    return result;
}

HRESULT paperroom_insert_bitmap(HWND window, const BYTE *pixels, DWORD width, DWORD height, DWORD tag) {
    LPRICHEDITOLE rich;
    IOleClientSite *site = NULL;
    ILockBytes *bytes = NULL;
    IStorage *storage = NULL;
    IOleObject *object = NULL;
    FORMATETC fmt = { CF_DIB, NULL, DVASPECT_CONTENT, -1, TYMED_HGLOBAL };
    BitmapData *data;
    REOBJECT info = {0};
    HRESULT hr;
    if (!pixels || width < 1 || width > 360 || height < 1 || height > 320 || !tag) return E_INVALIDARG;
    rich = editor_ole(window);
    if (!rich) return E_FAIL;
    data = HeapAlloc(GetProcessHeap(), 0, sizeof(*data) + width * height * 4);
    if (!data) { rich->lpVtbl->Release(rich); return E_OUTOFMEMORY; }
    data->iface.lpVtbl = &bitmap_vtable;
    data->references = 1;
    data->width = width;
    data->height = height;
    memcpy(data->pixels, pixels, width * height * 4);
    hr = rich->lpVtbl->GetClientSite(rich, &site);
    if (SUCCEEDED(hr)) hr = CreateILockBytesOnHGlobal(NULL, TRUE, &bytes);
    if (SUCCEEDED(hr)) hr = StgCreateDocfileOnILockBytes(bytes,
        STGM_CREATE | STGM_READWRITE | STGM_SHARE_EXCLUSIVE, 0, &storage);
    if (SUCCEEDED(hr)) hr = OleCreateStaticFromData(&data->iface, &IID_IOleObject,
        OLERENDER_FORMAT, &fmt, site, storage, (void **)&object);
    if (SUCCEEDED(hr)) hr = IOleObject_GetUserClassID(object, &info.clsid);
    if (SUCCEEDED(hr)) {
        info.cbStruct = sizeof(info);
        info.cp = (LONG)REO_CP_SELECTION;
        info.poleobj = object;
        info.pstg = storage;
        info.polesite = site;
        info.sizel.cx = MulDiv(width, 2540, 96);
        info.sizel.cy = MulDiv(height, 2540, 96);
        info.dvaspect = DVASPECT_CONTENT;
        info.dwFlags = REO_BELOWBASELINE;
        info.dwUser = tag;
        hr = rich->lpVtbl->InsertObject(rich, &info);
    }
    IDataObject_Release(&data->iface);
    if (object) IOleObject_Release(object);
    if (storage) IStorage_Release(storage);
    if (bytes) ILockBytes_Release(bytes);
    if (site) IOleClientSite_Release(site);
    rich->lpVtbl->Release(rich);
    return hr;
}

struct bitmap_position { LONG cp; DWORD tag; };
LONG paperroom_note_bitmaps(HWND window, struct bitmap_position *out, LONG capacity) {
    LPRICHEDITOLE rich = editor_ole(window);
    LONG n, i;
    if (!rich) return -1;
    n = rich->lpVtbl->GetObjectCount(rich);
    if (n < 0 || n > capacity) n = -1;
    for (i = 0; i < n; ++i) {
        REOBJECT object = {0};
        object.cbStruct = sizeof(object);
        if (FAILED(rich->lpVtbl->GetObject(rich, i, &object, REO_GETOBJ_NO_INTERFACES))) {
            n = -1;
            break;
        }
        out[i].cp = object.cp;
        out[i].tag = object.dwUser;
    }
    rich->lpVtbl->Release(rich);
    return n;
}
