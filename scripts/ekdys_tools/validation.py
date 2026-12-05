"""Common assertions and strict object construction for repository tools."""


def require(condition, code):
    if not condition:
        raise RuntimeError(code)


def unique_fields(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError("duplicate JSON field")
        result[key] = value
    return result
