#include <stdarg.h>
#include <stddef.h>
#include <stdio.h>

/* Param kind tags shared with Rust (crates/mod-ofx/src/lib.rs) */
#define KROMA_PK_DOUBLE   0
#define KROMA_PK_INT      1
#define KROMA_PK_BOOL     2
#define KROMA_PK_CHOICE   3
#define KROMA_PK_STRING   4
#define KROMA_PK_DOUBLE2D 5
#define KROMA_PK_RGB      6
#define KROMA_PK_RGBA     7
#define KROMA_PK_DOUBLE3D 8
#define KROMA_PK_INT2D    9
#define KROMA_PK_INT3D    10
#define KROMA_PK_OTHER    11

extern int kroma_ofx_param_kind(void *param);
extern int kroma_ofx_param_get_doubles(void *param, double *out, int count);
extern int kroma_ofx_param_get_ints(void *param, int *out, int count);
extern int kroma_ofx_param_get_string(void *param, char **out);
extern int kroma_ofx_param_set_doubles(void *param, const double *vals, int count);
extern int kroma_ofx_param_set_ints(void *param, const int *vals, int count);
extern int kroma_ofx_param_set_string(void *param, const char *val);
extern int kroma_ofx_post_message(void *handle, const char *msg_type, const char *msg_id, const char *text);

static int unpack_get(void *param, va_list ap) {
    int kind = kroma_ofx_param_kind(param);
    double d[4] = {0.0, 0.0, 0.0, 1.0};
    int iv[3] = {0, 0, 0};
    int st = 0;

    switch (kind) {
        case KROMA_PK_DOUBLE: {
            double *p0 = va_arg(ap, double *);
            st = kroma_ofx_param_get_doubles(param, d, 1);
            if (p0) *p0 = d[0];
            return st;
        }
        case KROMA_PK_DOUBLE2D: {
            double *p0 = va_arg(ap, double *);
            double *p1 = va_arg(ap, double *);
            st = kroma_ofx_param_get_doubles(param, d, 2);
            if (p0) *p0 = d[0];
            if (p1) *p1 = d[1];
            return st;
        }
        case KROMA_PK_RGB:
        case KROMA_PK_DOUBLE3D: {
            double *p0 = va_arg(ap, double *);
            double *p1 = va_arg(ap, double *);
            double *p2 = va_arg(ap, double *);
            st = kroma_ofx_param_get_doubles(param, d, 3);
            if (p0) *p0 = d[0];
            if (p1) *p1 = d[1];
            if (p2) *p2 = d[2];
            return st;
        }
        case KROMA_PK_RGBA: {
            double *p0 = va_arg(ap, double *);
            double *p1 = va_arg(ap, double *);
            double *p2 = va_arg(ap, double *);
            double *p3 = va_arg(ap, double *);
            st = kroma_ofx_param_get_doubles(param, d, 4);
            if (p0) *p0 = d[0];
            if (p1) *p1 = d[1];
            if (p2) *p2 = d[2];
            if (p3) *p3 = d[3];
            return st;
        }
        case KROMA_PK_INT:
        case KROMA_PK_BOOL:
        case KROMA_PK_CHOICE: {
            int *p0 = va_arg(ap, int *);
            st = kroma_ofx_param_get_ints(param, iv, 1);
            if (p0) *p0 = iv[0];
            return st;
        }
        case KROMA_PK_INT2D: {
            int *p0 = va_arg(ap, int *);
            int *p1 = va_arg(ap, int *);
            st = kroma_ofx_param_get_ints(param, iv, 2);
            if (p0) *p0 = iv[0];
            if (p1) *p1 = iv[1];
            return st;
        }
        case KROMA_PK_INT3D: {
            int *p0 = va_arg(ap, int *);
            int *p1 = va_arg(ap, int *);
            int *p2 = va_arg(ap, int *);
            st = kroma_ofx_param_get_ints(param, iv, 3);
            if (p0) *p0 = iv[0];
            if (p1) *p1 = iv[1];
            if (p2) *p2 = iv[2];
            return st;
        }
        case KROMA_PK_STRING: {
            char **p0 = va_arg(ap, char **);
            return kroma_ofx_param_get_string(param, p0);
        }
        default:
            return 0;
    }
}

static int unpack_set(void *param, va_list ap) {
    int kind = kroma_ofx_param_kind(param);
    double d[4];
    int iv[3];

    switch (kind) {
        case KROMA_PK_DOUBLE:
            d[0] = va_arg(ap, double);
            return kroma_ofx_param_set_doubles(param, d, 1);
        case KROMA_PK_DOUBLE2D:
            d[0] = va_arg(ap, double);
            d[1] = va_arg(ap, double);
            return kroma_ofx_param_set_doubles(param, d, 2);
        case KROMA_PK_RGB:
        case KROMA_PK_DOUBLE3D:
            d[0] = va_arg(ap, double);
            d[1] = va_arg(ap, double);
            d[2] = va_arg(ap, double);
            return kroma_ofx_param_set_doubles(param, d, 3);
        case KROMA_PK_RGBA:
            d[0] = va_arg(ap, double);
            d[1] = va_arg(ap, double);
            d[2] = va_arg(ap, double);
            d[3] = va_arg(ap, double);
            return kroma_ofx_param_set_doubles(param, d, 4);
        case KROMA_PK_INT:
        case KROMA_PK_BOOL:
        case KROMA_PK_CHOICE:
            iv[0] = va_arg(ap, int);
            return kroma_ofx_param_set_ints(param, iv, 1);
        case KROMA_PK_INT2D:
            iv[0] = va_arg(ap, int);
            iv[1] = va_arg(ap, int);
            return kroma_ofx_param_set_ints(param, iv, 2);
        case KROMA_PK_INT3D:
            iv[0] = va_arg(ap, int);
            iv[1] = va_arg(ap, int);
            iv[2] = va_arg(ap, int);
            return kroma_ofx_param_set_ints(param, iv, 3);
        case KROMA_PK_STRING: {
            const char *s = va_arg(ap, const char *);
            return kroma_ofx_param_set_string(param, s ? s : "");
        }
        default:
            return 0;
    }
}

int kroma_ofx_param_get_value(void *param, ...) {
    va_list ap;
    va_start(ap, param);
    int r = unpack_get(param, ap);
    va_end(ap);
    return r;
}

int kroma_ofx_param_get_value_at_time(void *param, double time, ...) {
    (void)time;
    va_list ap;
    va_start(ap, time);
    int r = unpack_get(param, ap);
    va_end(ap);
    return r;
}

int kroma_ofx_param_get_derivative(void *param, double time, ...) {
    (void)param;
    (void)time;
    return 0;
}

int kroma_ofx_param_get_integral(void *param, double t1, double t2, ...) {
    (void)param;
    (void)t1;
    (void)t2;
    return 0;
}

int kroma_ofx_param_set_value(void *param, ...) {
    va_list ap;
    va_start(ap, param);
    int r = unpack_set(param, ap);
    va_end(ap);
    return r;
}

int kroma_ofx_param_set_value_at_time(void *param, double time, ...) {
    (void)time;
    va_list ap;
    va_start(ap, time);
    int r = unpack_set(param, ap);
    va_end(ap);
    return r;
}

int kroma_ofx_message(void *handle, const char *msg_type, const char *msg_id, const char *fmt, ...) {
    char buf[1024];
    buf[0] = '\0';
    if (fmt) {
        va_list ap;
        va_start(ap, fmt);
        vsnprintf(buf, sizeof(buf), fmt, ap);
        va_end(ap);
    }
    return kroma_ofx_post_message(handle, msg_type, msg_id, buf);
}
