from typing import *

_T = TypeVar("_T")
_S = TypeVar("_S")
_F = TypeVar("_F")

# @param wrapped: the function that is replaced; @param assigned: the attributes that are taken over; @param updated: the attributes that are added to.
def wraps(wrapped: _F, assigned: Any = ..., updated: Any = ...) -> Callable[[Any], _F]: ...
# @param wrapper: the function that replaces it; @param wrapped: the function that is replaced; @param assigned: the attributes that are taken over; @param updated: the attributes that are added to.
def update_wrapper(wrapper: Any, wrapped: _F, assigned: Any = ..., updated: Any = ...) -> _F: ...
# @param cls: the class.
def total_ordering(cls: _F) -> _F: ...
# @param user_function: the function.
def cache(user_function: _F, /) -> _F: ...
# @param func: the function.
def singledispatch(func: _F) -> _F: ...

@overload
# @param maxsize: how many answers are kept; @param typed: whether arguments of two classes differ.
def lru_cache(maxsize: Callable[..., _T], typed: bool = False) -> Callable[..., _T]: ...
@overload
# @param maxsize: how many answers are kept; @param typed: whether arguments of two classes differ.
def lru_cache(maxsize: int | None = 128, typed: bool = False) -> Callable[[_F], _F]: ...

@overload
# @param function: the function; @param iterable: the values; @param initial: the first value.
def reduce(function: Callable[[_T, _S], _T], iterable: Iterable[_S], initial: _T, /) -> _T: ...
@overload
# @param function: the function; @param iterable: the values.
def reduce(function: Callable[[_T, _T], _T], iterable: Iterable[_T], /) -> _T: ...

class partial(Generic[_T]):
    func: Callable[..., _T]
    args: tuple[Any, ...]
    keywords: dict[str, Any]
    # @param func: the function; @param args: the arguments; @param kwargs: arguments by name.
    def __new__(cls, func: Callable[..., _T], /, *args: Any, **kwargs: Any) -> Self: ...
    # @param args: the arguments; @param kwargs: arguments by name.
    def __call__(self, /, *args: Any, **kwargs: Any) -> _T: ...

class partialmethod(Generic[_T]):
    # @param func: the function; @param args: the arguments; @param keywords: the arguments by name.
    def __init__(self, func: Callable[..., _T], /, *args: Any, **keywords: Any) -> None: ...
    # @param obj: the object; @param cls: the class.
    def __get__(self, obj: Any, cls: Any = None) -> Callable[..., _T]: ...

class cached_property(Generic[_T]):
    # @param func: the function.
    def __init__(self, func: Callable[[Any], _T]) -> None: ...
    # @param instance: the object, or `None`; @param owner: the class.
    def __get__(self, instance: object, owner: Any = None) -> _T: ...

class singledispatchmethod(Generic[_F]):
    # @param func: the function.
    def __init__(self, func: _F) -> None: ...
    # @param obj: the object; @param cls: the class.
    def __get__(self, obj: Any, cls: Any = None) -> _F: ...
