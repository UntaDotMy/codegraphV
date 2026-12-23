from typing import *

_T = TypeVar("_T")

class ContextVar(Generic[_T]):
    # @param name: the name; @param default: what is given without one.
    def __init__(self, name: str, *, default: _T = ...) -> None: ...
    @overload
    def get(self) -> _T: ...
    @overload
    # @param default: what is given without one.
    def get(self, default: None, /) -> _T | None: ...
    @overload
    # @param default: what is given without one.
    def get(self, default: _T, /) -> _T: ...
    # @param value: the value.
    def set(self, value: _T, /) -> Token[_T]: ...
    # @param token: what `set` gave.
    def reset(self, token: Token[_T], /) -> None: ...

class Token(Generic[_T]):
    var: ContextVar[_T]
    old_value: _T

class Context: ...

def copy_context() -> Context: ...
