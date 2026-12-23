from typing import *

_T = TypeVar("_T")

class _GeneratorContextManager(ContextManager[_T]):
    # @param func: the function.
    def __call__(self, func: Any) -> Any: ...

# @param func: the function.
def contextmanager(func: Callable[..., Iterator[_T]]) -> Callable[..., _GeneratorContextManager[_T]]: ...
# @param func: the function.
def asynccontextmanager(func: Callable[..., AsyncIterator[_T]]) -> Callable[..., AsyncContextManager[_T]]: ...

AbstractContextManager = ContextManager
AbstractAsyncContextManager = AsyncContextManager

class closing(ContextManager[_T]):
    # @param thing: what it is.
    def __init__(self, thing: _T) -> None: ...

class aclosing(AsyncContextManager[_T]):
    # @param thing: what it is.
    def __init__(self, thing: _T) -> None: ...

class nullcontext(ContextManager[_T]):
    # @param enter_result: what `with` gives.
    def __init__(self, enter_result: _T = None) -> None: ...

class suppress(ContextManager[None]): ...

class redirect_stdout(ContextManager[_T]):
    # @param new_target: the new object.
    def __init__(self, new_target: _T) -> None: ...

class redirect_stderr(ContextManager[_T]):
    # @param new_target: the new object.
    def __init__(self, new_target: _T) -> None: ...

class ExitStack:
    # @param cm: the context manager.
    def enter_context(self, cm: ContextManager[_T]) -> _T: ...
    def __enter__(self) -> Self: ...

class ContextDecorator: ...
