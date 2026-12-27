"""Gate entry-point precondition; must run before argument parsing or effects."""


def require_assertions():
    # An explicit raise survives -O/-OO; assertions must not guard this check.
    if not __debug__:
        raise SystemExit('Refusing optimized Python: gate safety assertions are required')
